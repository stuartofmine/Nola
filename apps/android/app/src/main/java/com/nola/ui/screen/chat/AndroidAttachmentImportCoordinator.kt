package com.nola.ui.screen.chat

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import com.nola.R
import com.nola.core.*
import com.nola.domain.model.ModelAttachment
import com.tom_roush.pdfbox.android.PDFBoxResourceLoader
import com.tom_roush.pdfbox.pdmodel.PDDocument
import com.tom_roush.pdfbox.text.PDFTextStripper
import java.io.*
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.serialization.Serializable
import org.json.JSONArray
import org.json.JSONObject

internal const val MAX_CHAT_ATTACHMENT_BYTES = 30 * 1024 * 1024
private const val CHAT_ATTACHMENT_MAX_AGE_MS = 7L * 24 * 60 * 60 * 1000L
private const val CHAT_ATTACHMENT_MAX_FILES = 200
internal const val LONG_PASTE_CHAR_THRESHOLD = 2_500
internal const val LONG_PASTE_LINE_THRESHOLD = 40
private const val DOCX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
private const val PPTX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.presentationml.presentation"
private const val XLSX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"

internal data class AndroidAttachmentImportRequest(
    val uris: List<Uri>,
    val hostDocumentParser: (suspend (filename: String, mimeType: String, bytes: ByteArray) -> String?)? = null,
)
internal data class AndroidAttachmentImportFailure(val uri: Uri, val displayName: String)
internal data class AndroidAttachmentImportResult(val attachments: List<AndroidChatAttachment>, val failures: List<AndroidAttachmentImportFailure>) {
    val failedCount: Int get() = failures.size
}
internal fun interface AndroidAttachmentImporter { suspend fun import(request: AndroidAttachmentImportRequest): AndroidAttachmentImportResult }

@Serializable
internal data class AndroidChatAttachment(
    val id: String = UUID.randomUUID().toString(), val name: String, val typeLabel: String, val sizeBytes: Int,
    val content: String, val extractionLabel: String, val contentDigest: String, val uri: String,
    val mimeType: String, val base64Data: String? = null, val stagedPath: String? = null,
) {
    /** Called on the submission IO dispatcher, after the draft has been captured.
     * Keep the original out of the persisted draft and never reopen a provider URI. */
    fun modelAttachment(context: Context): ModelAttachment {
        if (base64Data != null) return ModelAttachment(name, mimeType, base64Data)
        if (mimeType == "application/pdf" || mimeType == DOCX_MIME_TYPE || mimeType == PPTX_MIME_TYPE || mimeType == XLSX_MIME_TYPE) {
            val original = documentOriginal(context)
            return ModelAttachment(name, mimeType, original, content)
        }
        // Core represents unextracted files by name and MIME type. A private
        // Android cache path has no meaning to the Host or model.
        return ModelAttachment(name, mimeType, "", content)
    }

    private fun documentOriginal(context: Context): String {
        val failure = context.getString(R.string.chat_document_import_failed)
        val root = File(context.filesDir, "chat-attachments").canonicalFile
        val file = File(File(root, id), sanitizeAttachmentFileName(name))
        require(runCatching { UUID.fromString(id).toString() }.getOrNull() == id &&
            file.canonicalFile == file &&
            Files.isRegularFile(file.toPath(), NOFOLLOW_LINKS) &&
            file.length() == sizeBytes.toLong() && sizeBytes in 1..MAX_CHAT_ATTACHMENT_BYTES) { failure }
        val bytes = Files.newInputStream(file.toPath(), NOFOLLOW_LINKS).use {
            readLimitedAttachmentBytes(it, context = context)
        }
        require(attachmentDigest(bytes) == contentDigest) { failure }
        val valid = if (mimeType == "application/pdf") {
            bytes.size >= 5 && bytes.decodeToString(0, 5) == "%PDF-" && try {
                PDFBoxResourceLoader.init(context.applicationContext)
                PDDocument.load(bytes).use { !it.isEncrypted && it.numberOfPages > 0 }
            } catch (_: IOException) { false }
        } else {
            // The extractor also recognizes legacy Office types. Only forward
            // an OOXML package matching the chosen file, never a renamed archive.
            val requiredEntry = when (mimeType) {
                DOCX_MIME_TYPE -> "word/document.xml"
                PPTX_MIME_TYPE -> "ppt/presentation.xml"
                else -> "xl/workbook.xml"
            }
            try {
                java.util.zip.ZipFile(file).use { it.getEntry(requiredEntry) != null }
            } catch (_: IOException) { false }
        }
        if (!valid) {
            require(content.isNotBlank()) { failure }
            return ""
        }
        return Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    val sizeLabel: String get() = attachmentSizeLabel(sizeBytes)
}

internal class AndroidAttachmentImportCoordinator(
    context: Context, private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : AndroidAttachmentImporter {
    private val appContext = context.applicationContext
    private val contentResolver: ContentResolver = appContext.contentResolver
    private val intelligence by lazy { PersonalIntelligenceCore.from(appContext) }

    override suspend fun import(request: AndroidAttachmentImportRequest): AndroidAttachmentImportResult = withContext(ioDispatcher) {
        val attachments = mutableListOf<AndroidChatAttachment>(); val failures = mutableListOf<AndroidAttachmentImportFailure>()
        request.uris.forEach { uri ->
            runCatching { importOne(uri, request.hostDocumentParser).also(::recordImport) }
                .onSuccess { attachments += it }
                .onFailure { e ->
                    val name = uri.lastPathSegment ?: defaultAttachmentName()
                    failures += AndroidAttachmentImportFailure(uri, name); recordFailure(name, e)
                }
        }
        AndroidAttachmentImportResult(attachments, failures)
    }

    suspend fun contextDocument(uri: Uri): Pair<String, String> = withContext(ioDispatcher) {
        val name = displayName(uri) ?: uri.lastPathSegment ?: defaultAttachmentName()
        val bytes = contentResolver.openInputStream(uri)?.use { readLimitedAttachmentBytes(it, context = appContext) }
            ?: throw IOException(appContext.getString(R.string.chat_document_import_failed))
        val parsed = parseAttachment(name, contentResolver.getType(uri).orEmpty(), bytes, null, allowBinaryFallback = false)
        require(parsed.content.isNotBlank()) { appContext.getString(R.string.chat_document_import_failed) }
        name to parsed.content
    }

    suspend fun importPastedText(text: String, existingNames: Collection<String> = emptyList()): AndroidChatAttachment = withContext(ioDispatcher) {
        val bytes = text.toByteArray(Charsets.UTF_8)
        require(bytes.size <= MAX_CHAT_ATTACHMENT_BYTES) { appContext.getString(R.string.chat_attachment_exceeds_limit, "${MAX_CHAT_ATTACHMENT_BYTES / (1024 * 1024)} MB") }
        val filename = nextPastedTextFilename(existingNames); val id = UUID.randomUUID().toString()
        val (file, uri) = stageAttachmentFile(id, filename, bytes, allowFileUriFallback = true)
        AndroidChatAttachment(
            id, filename, "TXT", bytes.size, truncateDocumentText(text), appContext.getString(R.string.chat_attachment_extractor_core),
            attachmentDigest(bytes), uri.toString(), "text/plain", null, file.absolutePath,
        ).also { runCatching { recordImport(it) } }
    }

    private suspend fun importOne(uri: Uri, hostParser: (suspend (String, String, ByteArray) -> String?)?): AndroidChatAttachment {
        val bytes = contentResolver.openInputStream(uri)?.use { readLimitedAttachmentBytes(it, context = appContext) }
            ?: throw IOException(appContext.getString(R.string.chat_attachment_open_stream_failed))
        val name = displayName(uri) ?: uri.lastPathSegment ?: defaultAttachmentName()
        val declaredMime = contentResolver.getType(uri) ?: "*/*"
        val parsed = parseAttachment(name, declaredMime, bytes, hostParser, allowBinaryFallback = true)
        val id = UUID.randomUUID().toString()
        val (file, ownedUri) = stageAttachmentFile(id, name, bytes, allowFileUriFallback = false)
        return AndroidChatAttachment(
            id, name, parsed.typeLabel, bytes.size, parsed.content, parsed.extractionLabel, attachmentDigest(bytes),
            ownedUri.toString(), parsed.image?.mimeType ?: parsed.resolvedMimeType ?: declaredMime,
            parsed.image?.bytes?.let { Base64.encodeToString(it, Base64.NO_WRAP) }, file.absolutePath,
        )
    }

    private fun stageAttachmentFile(id: String, filename: String, bytes: ByteArray, allowFileUriFallback: Boolean): Pair<File, Uri> {
        val dir = File(appContext.filesDir, "chat-attachments").also { check(it.isDirectory || it.mkdirs()) }
        runCatching { pruneStaleChatAttachments(dir) }
        val itemDir = File(dir, id).also { check(it.isDirectory || it.mkdirs()) }
        val ownedFile = File(itemDir, sanitizeAttachmentFileName(filename)).apply { writeBytes(bytes) }
        val authority = "${appContext.packageName}.fileprovider"
        val ownedUri = if (allowFileUriFallback) runCatching { FileProvider.getUriForFile(appContext, authority, ownedFile) }.getOrElse { Uri.fromFile(ownedFile) }
        else FileProvider.getUriForFile(appContext, authority, ownedFile)
        return ownedFile to ownedUri
    }

    private fun displayName(uri: Uri): String? = contentResolver.query(uri, null, null, null, null)?.use { c ->
        val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
        if (idx >= 0 && c.moveToFirst()) c.getString(idx) else null
    }

    private fun defaultAttachmentName(): String = appContext.getString(R.string.chat_attachment_default_name)
    private fun truncateDocumentText(text: String): String =
        if (text.codePointCount(0, text.length) > DocumentLimits.MAX_DOCUMENT_CHARS) text.substring(0, text.offsetByCodePoints(0, DocumentLimits.MAX_DOCUMENT_CHARS)) else text

    private suspend fun parseAttachment(
        name: String, declaredMime: String, bytes: ByteArray, hostParser: (suspend (String, String, ByteArray) -> String?)?, allowBinaryFallback: Boolean = true,
    ): ParsedAndroidAttachment {
        prepareAndroidAttachmentImage(name, declaredMime, bytes, context = appContext)?.let { return ParsedAndroidAttachment("IMAGE", "Image", "", it, it.mimeType) }
        val payload = AgentCoreNative.nativeExtractDocument(JSONObject().put("name", name).put("mime", declaredMime).toString().toByteArray(), bytes)
        val result = payload?.let { JSONObject(it.decodeToString()) } ?: JSONObject().put("status", "unsupported")
        val format = result.optString("format", if (bytes.size >= 5 && bytes.decodeToString(0, 5) == "%PDF-") "pdf" else "unknown")
        val ext = name.substringAfterLast('.', "").uppercase()
        val fallbackMime = declaredMime.takeUnless { it.isBlank() || it == "*/*" }
            ?: ext.takeIf { it.isNotBlank() }?.let { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it.lowercase()) ?: if (it == "ZIP") "application/zip" else null }
            ?: "application/octet-stream"
        val mime = when (format) {
            "pdf" -> "application/pdf"; "docx" -> DOCX_MIME_TYPE; "ppt" -> "application/vnd.ms-powerpoint"; "pptx" -> PPTX_MIME_TYPE
            "spreadsheet" -> if (ext == "XLSX") XLSX_MIME_TYPE else fallbackMime
            "text" -> declaredMime.takeUnless { it.isBlank() || it == "*/*" } ?: "text/plain"
            else -> fallbackMime
        }
        val coreText = result.optString("text").takeIf { result.optBoolean("extracted") && it.isNotBlank() }
        val local = if (format == "pdf" && (coreText == null || result.has("pdf_plan"))) {
            try { recoverPdfPages(bytes, result.optJSONObject("pdf_plan")) ?: coreText } catch (c: CancellationException) { throw c } catch (_: Exception) { coreText }
        } else coreText
        val text = local ?: if (result.optString("status") == "unsupported" || format == "pdf") hostParser?.invoke(name, mime, bytes)?.trim() else null
        if (text.isNullOrBlank()) {
            if (allowBinaryFallback && bytes.isNotEmpty()) return ParsedAndroidAttachment(ext.ifBlank { "FILE" }, ext.ifBlank { "FILE" }, "", resolvedMimeType = mime)
            throw IllegalArgumentException(appContext.getString(R.string.chat_document_import_failed))
        }
        val label = if (format in setOf("pdf", "docx", "pptx", "html")) format.uppercase() else ext.ifBlank { "TEXT" }
        val extractor = appContext.getString(if (local != null) R.string.chat_attachment_extractor_core else R.string.chat_attachment_extractor_host)
        return ParsedAndroidAttachment(label, extractor, truncateDocumentText(text), resolvedMimeType = mime)
    }

    private suspend fun recoverPdfPages(bytes: ByteArray, plan: JSONObject?): String? {
        PDFBoxResourceLoader.init(appContext)
        val supplements = JSONArray()
        val recovery = PDDocument.load(bytes).use { doc ->
            val count = minOf(doc.numberOfPages, DocumentLimits.MAX_PDF_ATTACHMENT_PAGES)
            val base = plan ?: JSONObject().put("pages", JSONArray(List(count) { "" })).put("limited", count < doc.numberOfPages)
            val pages = base.getJSONArray("pages"); val stripper = PDFTextStripper(); var remaining = DocumentLimits.MAX_DOCUMENT_CHARS
            for (i in 0 until minOf(pages.length(), count)) {
                currentCoroutineContext().ensureActive()
                if (pages.optString(i).isNotBlank()) continue
                stripper.startPage = i + 1; stripper.endPage = i + 1
                val text = try { stripper.getText(doc).trim() } catch (_: IOException) { continue }
                if (text.isEmpty()) continue
                val len = minOf(remaining + 1, text.codePointCount(0, text.length))
                supplements.put(JSONObject().put("page", i + 1).put("text", text.substring(0, text.offsetByCodePoints(0, len))))
                remaining -= len; if (remaining <= 0) break
            }
            JSONObject().put("plan", base).put("supplements", supplements)
        }
        if (supplements.length() == 0) return null
        val merged = AgentCoreNative.nativeExtractDocument(JSONObject().put("operation", "merge_pdf_pages").toString().toByteArray(), recovery.toString().toByteArray()) ?: return null
        val res = JSONObject(merged.decodeToString())
        return res.optString("text").takeIf { res.optString("format") == "pdf" && res.optBoolean("extracted") && it.isNotBlank() }
    }

    private fun recordImport(a: AndroidChatAttachment) = intelligence.ingest(IntelligenceIngestRequest(listOf(IntelligenceEvent(
        id = UUID.randomUUID().toString(), source = "attachment", kind = "document.imported", subject = a.contentDigest,
        summary = appContext.getString(R.string.chat_attachment_import_summary, a.name, a.typeLabel, a.extractionLabel, a.sizeBytes),
        importance = 0.35, confidence = 1.0, tags = listOf("attachment", "document", a.typeLabel.lowercase(), a.name.lowercase()),
        dedupe_key = "attachment.import.${a.contentDigest}",
    ))))

    private fun recordFailure(name: String, error: Throwable) {
        val reason = error.message ?: error::class.java.simpleName
        intelligence.ingest(IntelligenceIngestRequest(listOf(IntelligenceEvent(
            source = "attachment", kind = "document.import_failed", subject = name,
            summary = appContext.getString(R.string.chat_attachment_import_failed_summary, name, reason),
            importance = 0.3, confidence = 1.0, tags = listOf("attachment", "failure", name.lowercase()),
            dedupe_key = "attachment.failure.$name.$reason",
        ))))
    }
}

private data class ParsedAndroidAttachment(
    val typeLabel: String, val extractionLabel: String, val content: String, val image: PreparedAndroidImage? = null, val resolvedMimeType: String? = null,
)

private val ATTACHMENT_UNSAFE_FILENAME_CHARS = Regex("[/\\\\\\u0000-\\u001F<>:\"|?*]")

internal fun shouldConvertPastedTextToFile(text: String): Boolean {
    if (text.length >= LONG_PASTE_CHAR_THRESHOLD) return true
    var newlines = 0; var i = 0
    while (i < text.length) {
        val ch = text[i]
        if (ch == '\n' || ch == '\r') {
            if (++newlines >= LONG_PASTE_LINE_THRESHOLD) return true
            if (ch == '\r' && i + 1 < text.length && text[i + 1] == '\n') i++
        }
        i++
    }
    return false
}

internal fun nextPastedTextFilename(existingNames: Collection<String>): String {
    val used = existingNames.mapTo(HashSet(existingNames.size)) { it.lowercase(Locale.ROOT) }
    var index = 1; while ("pasted-text-$index.txt" in used) index++
    return "pasted-text-$index.txt"
}

internal fun sanitizeAttachmentFileName(rawName: String): String {
    val cleaned = rawName.substringAfterLast('/').substringAfterLast('\\').trim().replace(ATTACHMENT_UNSAFE_FILENAME_CHARS, "_").trim()
    return if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") "attachment" else cleaned
}

internal fun pruneStaleChatAttachments(
    directory: File, nowMs: Long = System.currentTimeMillis(), maxAgeMs: Long = CHAT_ATTACHMENT_MAX_AGE_MS, maxFiles: Int = CHAT_ATTACHMENT_MAX_FILES,
) {
    if (!directory.isDirectory) return
    val retained = mutableListOf<File>()
    directory.listFiles()?.filter { (it.isFile || it.isDirectory) && !Files.isSymbolicLink(it.toPath()) }?.forEach { e ->
        if (nowMs - e.lastModified() > maxAgeMs) e.deleteRecursively() else retained += e
    }
    if (retained.size > maxFiles) {
        retained.sortBy { it.lastModified() }
        for (i in 0 until retained.size - maxFiles) retained[i].deleteRecursively()
    }
}

private fun attachmentDigest(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

internal fun readLimitedAttachmentBytes(input: InputStream, maximumBytes: Int = MAX_CHAT_ATTACHMENT_BYTES, context: Context? = null): ByteArray {
    val output = ByteArrayOutputStream(); val buffer = ByteArray(DEFAULT_BUFFER_SIZE); var remaining = maximumBytes + 1
    while (remaining > 0) {
        val read = input.read(buffer, 0, minOf(buffer.size, remaining))
        if (read <= 0) break
        output.write(buffer, 0, read); remaining -= read
    }
    val bytes = output.toByteArray()
    require(bytes.size <= maximumBytes) {
        val mb = maximumBytes / (1024 * 1024)
        val limitLabel = if (mb > 0) "$mb MB" else "${maxOf(1, maximumBytes / 1024)} KB"
        context?.getString(R.string.chat_attachment_exceeds_limit, limitLabel) ?: "Attachment exceeds the $limitLabel limit"
    }
    return bytes
}
