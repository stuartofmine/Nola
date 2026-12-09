package com.nola.ui.screen.chat

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import com.nola.core.IntelligenceEvent
import com.nola.core.IntelligenceIngestRequest
import com.nola.core.IntelligenceMemoryCandidate
import com.nola.core.PersonalIntelligenceCore
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.security.MessageDigest
import java.util.UUID
import java.util.zip.ZipInputStream
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val MAX_CHAT_ATTACHMENT_CHARS = 64_000
private const val MAX_CHAT_ATTACHMENT_BYTES = 30 * 1024 * 1024
private const val MAX_DOCX_DOCUMENT_XML_BYTES = 4 * 1024 * 1024
internal const val MAX_OPENXML_TOTAL_DECOMPRESSED_BYTES = 16 * 1024 * 1024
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

    private suspend fun importOne(
        uri: Uri,
        hostDocumentParser: (suspend (filename: String, mimeType: String, bytes: ByteArray) -> String?)?,
    ): AndroidChatAttachment {
        val bytes = contentResolver.openInputStream(uri)?.use { input ->
            readLimitedAttachmentBytes(input)
        } ?: throw java.io.IOException("Unable to open attachment stream")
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
        val image = prepareAndroidAttachmentImage(name, declaredMimeType, bytes)
        if (image != null) {
            return ParsedAndroidAttachment("IMAGE", "Image", "", image, image.mimeType)
        }

        val extension = name.substringAfterLast('.', "").lowercase()
        return when (classifyAndroidDocumentKind(name, declaredMimeType, bytes)) {
            AndroidDocumentKind.Pdf -> {
                val localText = runCatching {
                    com.tom_roush.pdfbox.android.PDFBoxResourceLoader.init(applicationContext)
                    com.tom_roush.pdfbox.pdmodel.PDDocument.load(bytes).use { document ->
                        com.tom_roush.pdfbox.text.PDFTextStripper().getText(document)
                    }.trim()
                }.getOrNull()?.takeIf { it.isNotEmpty() }
                if (localText != null) {
                    ParsedAndroidAttachment(
                        typeLabel = "PDF",
                        extractionLabel = "PDF text",
                        content = localText.take(MAX_CHAT_ATTACHMENT_CHARS),
                        resolvedMimeType = "application/pdf",
                    )
                } else {
                    val hostText = hostDocumentParser?.invoke(name, "application/pdf", bytes)
                        ?.trim()
                        ?.takeIf { it.isNotEmpty() }
                    require(hostText != null) { "PDF does not contain extractable text" }
                    ParsedAndroidAttachment(
                        typeLabel = "PDF",
                        extractionLabel = "Host parser",
                        content = hostText.take(MAX_CHAT_ATTACHMENT_CHARS),
                        resolvedMimeType = "application/pdf",
                    )
                }
            }
            AndroidDocumentKind.Docx -> {
                val localText = runCatching { extractDocxText(bytes).trim() }.getOrNull()?.takeIf { it.isNotEmpty() }
                val text = localText ?: hostDocumentParser?.invoke(name, DOCX_MIME_TYPE, bytes)?.trim()
                require(!text.isNullOrEmpty()) { "DOCX does not contain extractable text" }
                ParsedAndroidAttachment(
                    typeLabel = "DOCX",
                    extractionLabel = if (localText != null) "DOCX text" else "Host parser",
                    content = text.take(MAX_CHAT_ATTACHMENT_CHARS),
                    resolvedMimeType = DOCX_MIME_TYPE,
                )
            }
            AndroidDocumentKind.Pptx -> {
                val localText = runCatching { extractPptxText(bytes).trim() }.getOrNull()?.takeIf { it.isNotEmpty() }
                val text = localText ?: hostDocumentParser?.invoke(name, PPTX_MIME_TYPE, bytes)?.trim()
                require(!text.isNullOrEmpty()) { "PPTX does not contain extractable text" }
                ParsedAndroidAttachment(
                    typeLabel = "PPTX",
                    extractionLabel = if (localText != null) "PPTX text" else "Host parser",
                    content = text.take(MAX_CHAT_ATTACHMENT_CHARS),
                    resolvedMimeType = PPTX_MIME_TYPE,
                )
            }
            AndroidDocumentKind.Xlsx -> {
                val localText = runCatching { extractXlsxText(bytes).trim() }.getOrNull()?.takeIf { it.isNotEmpty() }
                val text = localText ?: hostDocumentParser?.invoke(name, XLSX_MIME_TYPE, bytes)?.trim()
                require(!text.isNullOrEmpty()) { "XLSX does not contain extractable text" }
                ParsedAndroidAttachment(
                    typeLabel = "XLSX",
                    extractionLabel = if (localText != null) "XLSX text" else "Host parser",
                    content = text.take(MAX_CHAT_ATTACHMENT_CHARS),
                    resolvedMimeType = XLSX_MIME_TYPE,
                )
            }
            AndroidDocumentKind.PlainText -> {
                val text = bytes.toString(Charsets.UTF_8).trim().take(MAX_CHAT_ATTACHMENT_CHARS)
                require(text.isNotEmpty()) { "Text file is empty" }
                val label = extension.takeIf { it.isNotEmpty() }?.uppercase() ?: "TEXT"
                val resolvedMime = if (declaredMimeType.isBlank() || declaredMimeType == "*/*") "text/plain" else declaredMimeType
                ParsedAndroidAttachment(label, "Local text", text, resolvedMimeType = resolvedMime)
            }
            AndroidDocumentKind.Unsupported -> {
                val hostText = hostDocumentParser?.invoke(name, declaredMimeType, bytes)
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() }
                if (hostText != null) {
                    val label = extension.takeIf { it.isNotEmpty() }?.uppercase() ?: "FILE"
                    ParsedAndroidAttachment(
                        typeLabel = label,
                        extractionLabel = "Host parser",
                        content = hostText.take(MAX_CHAT_ATTACHMENT_CHARS),
                        resolvedMimeType = declaredMimeType,
                    )
                } else {
                    error("Unsupported attachment type: .$extension")
                }
            }
        }
    }

    private fun recordImport(attachment: AndroidChatAttachment) {
        val eventId = UUID.randomUUID().toString()
        val tags = listOf(
            "attachment",
            "document",
            "文件",
            attachment.typeLabel.lowercase(),
            attachment.name.lowercase(),
        )
        val excerpt = attachment.content.trim().take(1_600)
        intelligence.ingest(
            IntelligenceIngestRequest(
                events = listOf(
                    IntelligenceEvent(
                        id = eventId,
                        source = "attachment",
                        kind = "document.imported",
                        subject = attachment.contentDigest,
                        summary = "Imported ${attachment.name} (${attachment.typeLabel}, " +
                            "${attachment.extractionLabel}, ${attachment.sizeBytes} bytes)",
                        importance = 0.7,
                        confidence = 1.0,
                        tags = tags,
                        dedupe_key = "attachment.import.${attachment.contentDigest}",
                    ),
                ),
                memory_candidates = if (excerpt.isEmpty()) {
                    emptyList()
                } else {
                    listOf(
                        IntelligenceMemoryCandidate(
                            semantic_key = "document.${attachment.contentDigest}",
                            statement = "File ${attachment.name} (${attachment.typeLabel}, " +
                                "${attachment.extractionLabel}) contains: $excerpt",
                            confidence = 0.92,
                            source_event_ids = listOf(eventId),
                            tags = tags,
                        ),
                    )
                },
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
                        summary = "Failed to import $name: $reason",
                        importance = 0.3,
                        confidence = 1.0,
                        tags = listOf("attachment", "failure", "文件", name.lowercase()),
                        dedupe_key = "attachment.failure.$name.$reason",
                    ),
                ),
            ),
        )
    }
}

internal enum class AndroidDocumentKind {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    PlainText,
    Unsupported,
}

private val PLAIN_TEXT_EXTENSIONS = setOf(
    "txt", "md", "markdown", "csv", "tsv", "json", "xml", "yaml", "yml", "log",
    "kt", "kts", "java", "swift", "rs", "py", "js", "ts", "tsx", "jsx", "html", "css",
)

internal fun isPdfMagicBytes(bytes: ByteArray): Boolean =
    bytes.size >= 5 &&
        bytes[0] == '%'.code.toByte() &&
        bytes[1] == 'P'.code.toByte() &&
        bytes[2] == 'D'.code.toByte() &&
        bytes[3] == 'F'.code.toByte() &&
        bytes[4] == '-'.code.toByte()

private fun isZipMagicBytes(bytes: ByteArray): Boolean =
    bytes.size >= 4 &&
        bytes[0] == 'P'.code.toByte() &&
        bytes[1] == 'K'.code.toByte() &&
        ((bytes[2] == 3.toByte() && bytes[3] == 4.toByte()) ||
            (bytes[2] == 5.toByte() && bytes[3] == 6.toByte()))

private fun sniffOpenXmlKind(bytes: ByteArray): AndroidDocumentKind? {
    if (!isZipMagicBytes(bytes)) return null
    return runCatching {
        ZipInputStream(ByteArrayInputStream(bytes)).use { archive ->
            var entries = 0
            while (entries < 256) {
                val entry = archive.nextEntry ?: break
                entries += 1
                when {
                    entry.name == "word/document.xml" -> return@use AndroidDocumentKind.Docx
                    entry.name == "ppt/presentation.xml" || entry.name.startsWith("ppt/slides/slide") ->
                        return@use AndroidDocumentKind.Pptx
                    entry.name == "xl/workbook.xml" -> return@use AndroidDocumentKind.Xlsx
                }
            }
            null
        }
    }.getOrNull()
}

internal fun classifyAndroidDocumentKind(
    name: String,
    declaredMimeType: String,
    bytes: ByteArray,
): AndroidDocumentKind {
    val extension = name.substringAfterLast('.', "").lowercase()
    val mime = declaredMimeType.substringBefore(';').trim().lowercase()
    return when {
        extension == "pdf" || mime == "application/pdf" || isPdfMagicBytes(bytes) -> AndroidDocumentKind.Pdf
        extension == "docx" || mime == DOCX_MIME_TYPE -> AndroidDocumentKind.Docx
        extension == "pptx" || mime == PPTX_MIME_TYPE -> AndroidDocumentKind.Pptx
        extension == "xlsx" || mime == XLSX_MIME_TYPE -> AndroidDocumentKind.Xlsx
        else -> sniffOpenXmlKind(bytes) ?: when {
            extension in PLAIN_TEXT_EXTENSIONS ||
                mime.startsWith("text/") ||
                mime == "application/json" ||
                mime == "application/xml" -> AndroidDocumentKind.PlainText
            else -> AndroidDocumentKind.Unsupported
        }
    }
}

private data class ParsedAndroidAttachment(
    val typeLabel: String,
    val extractionLabel: String,
    val content: String,
    val image: PreparedAndroidImage? = null,
    val resolvedMimeType: String? = null,
)

private fun extractDocxText(bytes: ByteArray): String {
    ZipInputStream(ByteArrayInputStream(bytes)).use { archive ->
        while (true) {
            val entry = archive.nextEntry ?: break
            if (entry.name == "word/document.xml") {
                val xml = readLimitedAttachmentBytes(
                    input = archive,
                    maximumBytes = MAX_DOCX_DOCUMENT_XML_BYTES,
                ).toString(Charsets.UTF_8)
                return xml
                    .replace(Regex("</w:p>"), "\n")
                    .replace(Regex("</w:tab>"), "\t")
                    .replace(Regex("<[^>]+>"), "")
                    .replace("&amp;", "&")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
            }
        }
    }
    return ""
}

private fun decodeXmlEntities(text: String): String =
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")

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

internal fun extractPptxText(
    bytes: ByteArray,
    maxTotalDecompressedBytes: Int = MAX_OPENXML_TOTAL_DECOMPRESSED_BYTES,
): String {
    val slides = mutableListOf<Pair<Int, String>>()
    val notes = mutableListOf<Pair<Int, String>>()
    var totalDecompressedBytes = 0
    ZipInputStream(ByteArrayInputStream(bytes)).use { archive ->
        while (true) {
            val entry = archive.nextEntry ?: break
            val slideNum = entry.name.removePrefix("ppt/slides/slide").removeSuffix(".xml")
                .takeIf { entry.name.startsWith("ppt/slides/slide") && entry.name.endsWith(".xml") }
                ?.toIntOrNull()
            val noteNum = entry.name.removePrefix("ppt/notesSlides/notesSlide").removeSuffix(".xml")
                .takeIf { entry.name.startsWith("ppt/notesSlides/notesSlide") && entry.name.endsWith(".xml") }
                ?.toIntOrNull()
            if (slideNum != null || noteNum != null) {
                val remainingBudget = maxTotalDecompressedBytes - totalDecompressedBytes
                require(remainingBudget > 0) {
                    "PPTX decompressed content exceeds limit"
                }
                val entryLimit = minOf(MAX_DOCX_DOCUMENT_XML_BYTES, remainingBudget)
                val entryBytes = readLimitedAttachmentBytes(
                    input = archive,
                    maximumBytes = entryLimit,
                )
                totalDecompressedBytes += entryBytes.size
                val xml = entryBytes.toString(Charsets.UTF_8)
                val text = decodeXmlEntities(
                    xml.replace(Regex("</a:p>"), "\n")
                        .replace(Regex("<a:br\\s*/>"), "\n")
                        .replace(Regex("<[^>]+>"), "")
                ).lines().map { it.trim() }.filter { it.isNotEmpty() }.joinToString("\n")
                if (text.isNotEmpty()) {
                    if (slideNum != null) slides += slideNum to text
                    if (noteNum != null) notes += noteNum to text
                }
            }
        }
    }
    val sections = buildList {
        slides.sortedBy { it.first }.forEach { (idx, text) -> add("[Slide $idx]\n$text") }
        notes.sortedBy { it.first }.forEach { (idx, text) -> add("[Slide $idx Notes]\n$text") }
    }
    return sections.joinToString("\n\n").take(MAX_CHAT_ATTACHMENT_CHARS)
}

internal fun extractXlsxText(
    bytes: ByteArray,
    maxTotalDecompressedBytes: Int = MAX_OPENXML_TOTAL_DECOMPRESSED_BYTES,
): String {
    var totalDecompressedBytes = 0
    var sharedStrings: List<String> = emptyList()
    // Pass 1: locate and parse sharedStrings.xml first so worksheets can be
    // extracted streamingly without retaining all raw sheet XML strings in RAM.
    ZipInputStream(ByteArrayInputStream(bytes)).use { archive ->
        while (true) {
            val entry = archive.nextEntry ?: break
            if (entry.name == "xl/sharedStrings.xml") {
                val remainingBudget = maxTotalDecompressedBytes - totalDecompressedBytes
                require(remainingBudget > 0) {
                    "XLSX decompressed content exceeds limit"
                }
                val entryLimit = minOf(MAX_DOCX_DOCUMENT_XML_BYTES, remainingBudget)
                val entryBytes = readLimitedAttachmentBytes(
                    input = archive,
                    maximumBytes = entryLimit,
                )
                totalDecompressedBytes += entryBytes.size
                val xml = entryBytes.toString(Charsets.UTF_8)
                sharedStrings = Regex("<si\\b[^>]*>(.*?)</si>", RegexOption.DOT_MATCHES_ALL)
                    .findAll(xml)
                    .map { match ->
                        decodeXmlEntities(
                            Regex("<t\\b[^>]*>(.*?)</t>", RegexOption.DOT_MATCHES_ALL)
                                .findAll(match.groupValues[1])
                                .joinToString("") { it.groupValues[1] }
                        )
                    }
                    .toList()
                break
            }
        }
    }

    val rowRegex = Regex("<row\\b[^>]*>(.*?)</row>", RegexOption.DOT_MATCHES_ALL)
    val cellRegex = Regex("<c\\b([^>]*)>(.*?)</c>", RegexOption.DOT_MATCHES_ALL)
    val valRegex = Regex("<(?:v|t)\\b[^>]*>(.*?)</(?:v|t)>", RegexOption.DOT_MATCHES_ALL)
    val typeAttrRegex = Regex("""\bt="([^"]+)"""")

    // Pass 2: stream each worksheet entry one at a time, enforcing the cumulative
    // decompressed byte budget and discarding raw XML immediately after extraction.
    val extractedSheets = mutableListOf<Pair<Int, String>>()
    ZipInputStream(ByteArrayInputStream(bytes)).use { archive ->
        while (true) {
            val entry = archive.nextEntry ?: break
            if (entry.name.startsWith("xl/worksheets/sheet") && entry.name.endsWith(".xml")) {
                val sheetNum = entry.name.removePrefix("xl/worksheets/sheet")
                    .removeSuffix(".xml").toIntOrNull() ?: continue
                val remainingBudget = maxTotalDecompressedBytes - totalDecompressedBytes
                require(remainingBudget > 0) {
                    "XLSX decompressed content exceeds limit"
                }
                val entryLimit = minOf(MAX_DOCX_DOCUMENT_XML_BYTES, remainingBudget)
                val entryBytes = readLimitedAttachmentBytes(
                    input = archive,
                    maximumBytes = entryLimit,
                )
                totalDecompressedBytes += entryBytes.size
                val xml = entryBytes.toString(Charsets.UTF_8)
                val rows = rowRegex.findAll(xml).take(500).mapNotNull { rowMatch ->
                    val cells = cellRegex.findAll(rowMatch.groupValues[1]).map { cellMatch ->
                        val attrs = cellMatch.groupValues[1]
                        val body = cellMatch.groupValues[2]
                        val cellType = typeAttrRegex.find(attrs)?.groupValues?.get(1) ?: ""
                        val rawVal = valRegex.findAll(body).joinToString("") { it.groupValues[1] }
                        val resolved = if (cellType == "s") {
                            rawVal.trim().toIntOrNull()?.let { sharedStrings.getOrNull(it) } ?: rawVal
                        } else {
                            decodeXmlEntities(rawVal)
                        }
                        resolved.trim()
                    }.toList()
                    cells.takeIf { list -> list.any { it.isNotEmpty() } }?.joinToString(" | ")
                }.toList()
                if (rows.isNotEmpty()) {
                    extractedSheets += sheetNum to "[Sheet $sheetNum]\n${rows.joinToString("\n")}"
                }
            }
        }
    }
    return extractedSheets
        .sortedBy { it.first }
        .joinToString("\n\n") { it.second }
        .take(MAX_CHAT_ATTACHMENT_CHARS)
}

private fun attachmentDigest(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256")
        .digest(bytes)
        .joinToString("") { byte -> "%02x".format(byte) }

internal fun readLimitedAttachmentBytes(
    input: InputStream,
    maximumBytes: Int = MAX_CHAT_ATTACHMENT_BYTES,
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
        "Attachment exceeds the $limitLabel limit"
    }
    return bytes
}
