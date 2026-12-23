package com.nola.util

import android.content.Context
import android.os.SystemClock
import java.io.File
import java.time.Instant
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

internal enum class DiagnosticLevel { ERROR, WARN, INFO, DEBUG }

internal class DiagnosticLogPolicy(
    private val readNormal: () -> String?,
    private val writeNormal: (String) -> Unit,
    private val clock: () -> Long,
) {
    private var debugUntil: Long? = null

    @Synchronized
    fun effectiveLevel(): DiagnosticLevel {
        if (debugUntil?.let { clock() < it } == true) return DiagnosticLevel.DEBUG
        return DiagnosticLevel.entries.firstOrNull { it != DiagnosticLevel.DEBUG && it.name == readNormal() }
            ?: DiagnosticLevel.WARN
    }

    @Synchronized
    fun select(level: DiagnosticLevel) {
        if (level == DiagnosticLevel.DEBUG) {
            debugUntil = clock() + 30 * 60 * 1000L
        } else {
            writeNormal(level.name)
            debugUntil = null
        }
    }
}

/** App-owned diagnostic events only; do not pass user text, paths, URLs or exception messages. */
internal object DiagnosticLog {
    private const val MAX_BYTES = 256 * 1024
    private val executor = ThreadPoolExecutor(1, 1, 30L, TimeUnit.SECONDS, ArrayBlockingQueue(256),
        ThreadPoolExecutor.DiscardPolicy()).apply { allowCoreThreadTimeOut(true) }
    private val fileLock = Any()
    @Volatile private var file: File? = null
    @Volatile private var policy: DiagnosticLogPolicy? = null

    fun initialize(context: Context) {
        val prefs = context.getSharedPreferences("diagnostics", Context.MODE_PRIVATE)
        file = File(context.filesDir, "diagnostics/client.log")
        policy = DiagnosticLogPolicy({ prefs.getString("normalLevel", null) },
            { prefs.edit().putString("normalLevel", it).apply() }, SystemClock::elapsedRealtime)
    }

    fun effectiveLevel() = policy?.effectiveLevel() ?: DiagnosticLevel.WARN
    fun select(level: DiagnosticLevel) { policy?.select(level) }
    fun d(tag: String, event: String) = record(DiagnosticLevel.DEBUG, tag, event)
    fun i(tag: String, event: String) = record(DiagnosticLevel.INFO, tag, event)
    fun w(tag: String, event: String, failure: Throwable? = null) = record(DiagnosticLevel.WARN, tag, event, failure)
    fun e(tag: String, event: String, failure: Throwable? = null) = record(DiagnosticLevel.ERROR, tag, event, failure)

    private fun record(level: DiagnosticLevel, tag: String, event: String, failure: Throwable? = null) {
        val target = file ?: return
        if (level.ordinal > effectiveLevel().ordinal) return
        val kind = failure?.javaClass?.simpleName?.let { " ($it)" }.orEmpty()
        val line = "${Instant.now()} [$level][$tag] ${event.take(1000)}$kind\n".toByteArray(Charsets.UTF_8)
        executor.execute {
            try {
                synchronized(fileLock) {
                    target.parentFile?.mkdirs()
                    if (target.length() + line.size > MAX_BYTES) {
                        val backup = File(target.parentFile, "${target.name}.1")
                        if (backup.exists()) backup.delete()
                        target.renameTo(backup)
                        target.writeBytes(line)
                    } else {
                        target.appendBytes(line)
                    }
                }
            } catch (_: java.io.IOException) {
                android.util.Log.w("NolaDiagnostics", "Unable to write the client diagnostic file")
            }
        }
    }

    fun preview(): String = synchronized(fileLock) {
        val target = file ?: return@synchronized ""
        val backup = File(target.parentFile, "${target.name}.1")
        val lines = ArrayList<String>()
        if (backup.isFile) backup.bufferedReader().use { lines.addAll(it.readLines().takeLast(200)) }
        if (target.isFile) target.bufferedReader().use { lines.addAll(it.readLines().takeLast(400)) }
        lines.takeLast(400).joinToString("\n")
    }
}
