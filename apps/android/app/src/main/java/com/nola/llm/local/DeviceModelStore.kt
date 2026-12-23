package com.nola.llm.local

import com.nola.core.NolaJson
import android.content.Context
import dagger.hilt.android.qualifiers.ApplicationContext
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.time.Instant
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString

@Serializable
data class DeviceModelRecord(
    val id: String,
    val displayName: String,
    val fileName: String,
    val sourceUrl: String,
    val sha256: String,
    val byteSize: Long,
    val contextWindow: Int,
    val recommendedRamBytes: Long,
    val installedAt: String,
)

data class DeviceModelDownloadProgress(
    val downloadedBytes: Long,
    val totalBytes: Long?,
)

data class DeviceModelDownloadState(
    val downloadingModelId: String? = null,
    val downloadingDisplayName: String? = null,
    val progress: Float? = null,
    val downloadedBytes: Long = 0L,
    val totalBytes: Long? = null,
    val completedModelId: String? = null,
    val completedDisplayName: String? = null,
    val error: String? = null,
)

@Singleton
class DeviceModelStore @Inject constructor(
    @ApplicationContext private val context: Context,
) {
    private val directory = File(context.filesDir, "models")
    private val manifestLock = Any()
    private val manifest = File(directory, "manifest.json")
    private val json = NolaJson.Pretty
    private val downloadScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _downloadState = MutableStateFlow(DeviceModelDownloadState())
    val downloadState: StateFlow<DeviceModelDownloadState> = _downloadState.asStateFlow()
    @Volatile
    private var activeDownloadJob: Job? = null
    @Volatile
    private var activeDownloadModelId: String? = null
    private val explicitCancelIds = java.util.Collections.synchronizedSet(mutableSetOf<String>())

    fun startDownload(entry: DeviceModelCatalogEntry, source: LocalModelDownloadSource) {
        if (activeDownloadJob?.isActive == true) return
        explicitCancelIds.remove(entry.id)
        activeDownloadModelId = entry.id
        _downloadState.value = DeviceModelDownloadState(
            downloadingModelId = entry.id,
            downloadingDisplayName = entry.displayName,
            progress = null,
            downloadedBytes = 0L,
            totalBytes = entry.byteSize.takeIf { it > 0L },
        )
        var lastEmittedTimeMs = Long.MIN_VALUE
        var lastEmittedFraction = -1f
        activeDownloadJob = downloadScope.launch {
            val currentJob = coroutineContext[Job]
            try {
                install(
                    id = entry.id,
                    displayName = entry.displayName,
                    sourceUrl = entry.downloadUrl(source),
                    expectedSha256 = entry.sha256,
                    contextWindow = entry.contextWindow,
                    recommendedRamBytes = entry.recommendedRamBytes,
                ) { progress ->
                    if (activeDownloadJob !== currentJob) return@install
                    val total = progress.totalBytes?.takeIf { it > 0L }
                    val fraction = total?.let { (progress.downloadedBytes.toFloat() / it.toFloat()).coerceIn(0f, 1f) }
                    val nowMs = System.nanoTime() / 1_000_000L
                    if (shouldEmitDownloadProgress(
                            downloadedBytes = progress.downloadedBytes,
                            totalBytes = total,
                            nowMs = nowMs,
                            lastEmittedTimeMs = lastEmittedTimeMs,
                            lastEmittedFraction = lastEmittedFraction,
                        )
                    ) {
                        lastEmittedTimeMs = nowMs
                        if (fraction != null) lastEmittedFraction = fraction
                        _downloadState.update { state ->
                            state.copy(
                                progress = fraction,
                                downloadedBytes = progress.downloadedBytes,
                                totalBytes = total,
                            )
                        }
                    }
                }
                if (activeDownloadJob === currentJob) {
                    _downloadState.value = DeviceModelDownloadState(
                        completedModelId = entry.id,
                        completedDisplayName = entry.displayName,
                    )
                }
            } catch (cancelled: CancellationException) {
                if (explicitCancelIds.remove(entry.id)) {
                    partialFile(entry.id).delete()
                }
                if (activeDownloadJob === currentJob) {
                    _downloadState.value = DeviceModelDownloadState()
                }
                throw cancelled
            } catch (error: Throwable) {
                if (activeDownloadJob === currentJob) {
                    _downloadState.value = DeviceModelDownloadState(
                        error = error.message.orEmpty(),
                    )
                }
            } finally {
                if (activeDownloadJob === currentJob) {
                    if (activeDownloadModelId == entry.id) {
                        activeDownloadModelId = null
                    }
                    activeDownloadJob = null
                }
            }
        }
    }

    fun cancelDownload() {
        val modelId = activeDownloadModelId ?: _downloadState.value.downloadingModelId
        if (modelId != null) {
            explicitCancelIds.add(modelId)
        }
        val job = activeDownloadJob
        activeDownloadJob = null
        activeDownloadModelId = null
        _downloadState.update {
            it.copy(
                downloadingModelId = null,
                downloadingDisplayName = null,
                progress = null,
                downloadedBytes = 0L,
                totalBytes = null,
            )
        }
        job?.cancel()
        if (modelId != null) {
            downloadScope.launch {
                job?.join()
                if (explicitCancelIds.remove(modelId)) {
                    partialFile(modelId).delete()
                }
            }
        }
    }

    fun consumeTerminalDownloadEvent() {
        _downloadState.update { it.copy(completedModelId = null, completedDisplayName = null, error = null) }
    }

    suspend fun installedModels(): List<DeviceModelRecord> = withContext(Dispatchers.IO) {
        readManifest().filter { record ->
            val file = modelFile(record)
            file.isFile && file.length() == record.byteSize
        }
    }

    suspend fun install(
        id: String,
        displayName: String,
        sourceUrl: String,
        expectedSha256: String,
        contextWindow: Int,
        recommendedRamBytes: Long,
        onProgress: (DeviceModelDownloadProgress) -> Unit = {},
    ): DeviceModelRecord = withContext(Dispatchers.IO) {
        require(id.matches(Regex("[A-Za-z0-9._-]+"))) { "Invalid model identifier" }
        require(expectedSha256.isBlank() || expectedSha256.matches(Regex("[A-Fa-f0-9]{64}"))) { "A complete SHA-256 digest is required" }
        require(contextWindow > 0) { "Context window must be positive" }
        require(recommendedRamBytes > 0) { "Recommended RAM must be positive" }

        directory.mkdirs()
        val partial = partialFile(id)

        var existingBytes = if (partial.isFile) partial.length() else 0L
        var retriedFromStart = false

        while (true) {
            val connection = (URL(sourceUrl).openConnection() as HttpURLConnection).apply {
                connectTimeout = 15_000
                readTimeout = 30_000
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", "Nola-Android")
                if (existingBytes > 0L) {
                    setRequestProperty("Range", "bytes=$existingBytes-")
                }
            }
            try {
                connection.connect()
                val statusCode = connection.responseCode
                if (statusCode == 416 && existingBytes > 0L && !retriedFromStart) {
                    partial.delete()
                    existingBytes = 0L
                    retriedFromStart = true
                    continue
                }
                require(statusCode in 200..299) {
                    "Model download failed with HTTP $statusCode"
                }
                val isPartialResume = statusCode == HttpURLConnection.HTTP_PARTIAL && existingBytes > 0L
                val resumeOffset = if (isPartialResume) existingBytes else 0L
                val contentLength = connection.contentLengthLong.takeIf { it > 0 }
                val total = contentLength?.let { if (isPartialResume) resumeOffset + it else it }
                var lastProgressTimeMs = Long.MIN_VALUE
                var lastProgressFraction = -1f
                var lastProgressBytes = -1L
                if (resumeOffset > 0L) {
                    val nowMs = System.nanoTime() / 1_000_000L
                    lastProgressTimeMs = nowMs
                    lastProgressBytes = resumeOffset
                    if (total != null && total > 0L) {
                        lastProgressFraction = (resumeOffset.toFloat() / total.toFloat()).coerceIn(0f, 1f)
                    }
                    onProgress(DeviceModelDownloadProgress(resumeOffset, total))
                }
                connection.inputStream.use { input ->
                    java.io.FileOutputStream(partial, isPartialResume).buffered().use { output ->
                        val buffer = ByteArray(DOWNLOAD_BUFFER_BYTES)
                        var downloaded = resumeOffset
                        while (true) {
                            currentCoroutineContext().ensureActive()
                            val count = input.read(buffer)
                            if (count < 0) break
                            output.write(buffer, 0, count)
                            downloaded += count
                            val nowMs = System.nanoTime() / 1_000_000L
                            if (shouldEmitDownloadProgress(
                                    downloadedBytes = downloaded,
                                    totalBytes = total,
                                    nowMs = nowMs,
                                    lastEmittedTimeMs = lastProgressTimeMs,
                                    lastEmittedFraction = lastProgressFraction,
                                )
                            ) {
                                lastProgressTimeMs = nowMs
                                lastProgressBytes = downloaded
                                if (total != null && total > 0L) {
                                    lastProgressFraction = (downloaded.toFloat() / total.toFloat()).coerceIn(0f, 1f)
                                }
                                onProgress(DeviceModelDownloadProgress(downloaded, total))
                            }
                        }
                        if (downloaded != lastProgressBytes) {
                            onProgress(DeviceModelDownloadProgress(downloaded, total))
                        }
                    }
                }
                break
            } finally {
                connection.disconnect()
            }
        }

        val actualSha256 = sha256(partial)
        if (expectedSha256.isNotBlank() && !actualSha256.equals(expectedSha256, ignoreCase = true)) {
            partial.delete()
            throw IllegalArgumentException("Model checksum verification failed")
        }
        currentCoroutineContext().ensureActive()
        synchronized(manifestLock) {
            val records = readManifest()
            val previous = records.firstOrNull { it.id == id }
            // Leave the previous file reachable until the new manifest is committed.
            val preferred = File(directory, "$id.gguf")
            val target = if (preferred.exists()) File(directory, "${java.util.UUID.randomUUID()}.gguf") else preferred
            val record = DeviceModelRecord(
                id = id,
                displayName = displayName,
                fileName = target.name,
                sourceUrl = sourceUrl,
                sha256 = actualSha256,
                byteSize = partial.length(),
                contextWindow = contextWindow,
                recommendedRamBytes = recommendedRamBytes,
                installedAt = Instant.now().toString(),
            )
            val updated = records.filterNot { it.id == id } + record
            check(partial.renameTo(target)) { "Could not atomically install model" }
            try {
                writeManifest(updated)
            } catch (failure: Throwable) {
                target.delete() // If removal fails, expose the file for confirmed cleanup.
                throw failure
            }
            if (previous != null && updated.none { it.fileName == previous.fileName }) {
                val oldFile = modelFile(previous)
                if (oldFile.parentFile == directory && oldFile.isFile && oldFile.canonicalFile == oldFile.absoluteFile) {
                    oldFile.delete()
                }
            }
            record
        }
    }

    data class UnlistedFile(val name: String, val size: Long, val modified: Long)

    private fun unlistedFilesLocked(): List<UnlistedFile> {
        val listed = readManifest().mapTo(mutableSetOf()) { it.fileName }
        return directory.listFiles().orEmpty().filter {
            it.name.endsWith(".gguf") && it.name !in listed && it.isFile && it.canonicalFile == it.absoluteFile
        }.map { UnlistedFile(it.name, it.length(), it.lastModified()) }
    }

    suspend fun unlistedFiles() = withContext(Dispatchers.IO) {
        synchronized(manifestLock) { unlistedFilesLocked() }
    }

    suspend fun deleteUnlisted(file: UnlistedFile) = withContext(Dispatchers.IO) {
        synchronized(manifestLock) {
            check(file in unlistedFilesLocked() && File(directory, file.name).delete()) {
                context.getString(com.nola.R.string.ui_edit_review_version)
            }
        }
    }

    suspend fun delete(id: String, activeModelId: String?) = withContext(Dispatchers.IO) {
        synchronized(manifestLock) {
            require(id != activeModelId) { "Stop the model before deleting it" }
            val records = readManifest()
            val record = records.firstOrNull { it.id == id } ?: return@synchronized
            check(modelFile(record).delete() || !modelFile(record).exists()) { "Could not delete model file" }
            writeManifest(records.filterNot { it.id == id })
        }
    }

    fun modelPath(record: DeviceModelRecord): String = modelFile(record).absolutePath

    private fun modelFile(record: DeviceModelRecord): File = File(directory, record.fileName)

    private fun partialFile(id: String): File = File(directory, "$id.gguf.partial")

    companion object {
        private const val DOWNLOAD_BUFFER_BYTES = 64 * 1024
        internal const val PROGRESS_THROTTLE_MS = 100L
        internal const val PROGRESS_MIN_FRACTION_DELTA = 0.005f

        internal fun shouldEmitDownloadProgress(
            downloadedBytes: Long,
            totalBytes: Long?,
            nowMs: Long,
            lastEmittedTimeMs: Long,
            lastEmittedFraction: Float,
        ): Boolean {
            if (lastEmittedTimeMs == Long.MIN_VALUE) return true
            if (totalBytes != null && totalBytes > 0L && downloadedBytes >= totalBytes) return true
            if (nowMs - lastEmittedTimeMs >= PROGRESS_THROTTLE_MS) return true
            if (totalBytes != null && totalBytes > 0L && lastEmittedFraction >= 0f) {
                val fraction = (downloadedBytes.toFloat() / totalBytes.toFloat()).coerceIn(0f, 1f)
                if (fraction - lastEmittedFraction >= PROGRESS_MIN_FRACTION_DELTA) return true
            }
            return false
        }
    }

    private fun readManifest(): List<DeviceModelRecord> {
        if (!manifest.isFile) return emptyList()
        return json.decodeFromString(manifest.readText())
    }

    private fun writeManifest(records: List<DeviceModelRecord>) {
        directory.mkdirs()
        val temporary = File(directory, "manifest.json.partial")
        temporary.writeText(json.encodeToString(records))
        check(temporary.renameTo(manifest)) { "Could not atomically update model manifest" }
    }

    private suspend fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().buffered().use { input ->
            val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
            while (true) {
                currentCoroutineContext().ensureActive()
                val count = input.read(buffer)
                if (count < 0) break
                digest.update(buffer, 0, count)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }
}
