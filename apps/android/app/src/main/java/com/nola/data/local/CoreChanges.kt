package com.nola.data.local

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.nola.util.DiagnosticLog as Log
import dagger.hilt.EntryPoint
import dagger.hilt.InstallIn
import dagger.hilt.android.EntryPointAccessors
import dagger.hilt.components.SingletonComponent
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** A conversation that works by itself, or waits for the person. Core finds and words it. */
data class LiveChat(val waiting: Boolean, val text: String) {
    companion object {
        fun decode(raw: JsonObject) = LiveChat(raw.getValue("waiting").jsonPrimitive.boolean, raw.getValue("text").jsonPrimitive.content)
    }
}

/**
 * What changed in Core, by topic. Core decides which stored records affect
 * which topic, so a screen names the topics it shows and never tracks writers.
 */
class CoreChanges internal constructor(private val runtime: AndroidApplicationRuntime) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var cursor: String? = null
    private var counts = emptyMap<String, Long>()

    private val _live = MutableStateFlow(emptyMap<String, LiveChat>())

    /** What conversation lists mark on their rows, by conversation. Read with [versions]. */
    val live: StateFlow<Map<String, LiveChat>> = _live.asStateFlow()

    /** Changes seen per topic. The cursor survives a pause, so nothing written meanwhile is lost. */
    val versions: StateFlow<Map<String, Long>> = flow {
        while (true) {
            val writes = runtime.writes.value
            try {
                read()?.let { topics ->
                    counts = counts + topics.map { it to (counts[it] ?: 0L) + 1L }
                    emit(counts)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                Log.w("CoreChanges", "Change feed read failed", error)
                _live.value = emptyMap()
                delay(RETRY_MS)
            }
            // A write from this app wakes at once. The timer covers agent runs and native workers.
            withTimeoutOrNull(POLL_MS) { runtime.writes.first { it != writes } }
        }
    }.stateIn(scope, SharingStarted.WhileSubscribed(STOP_MS), emptyMap())

    /** Re-emits when any of [topics] changed. Starts with the current count. */
    fun of(vararg topics: String): Flow<Long> =
        versions.map { counts -> total(counts, topics) }.distinctUntilChanged()

    private fun read(): List<String>? {
        val since = cursor
        val reply = runtime.executeQuery(runtime.cmd("changes_since") {
            since?.let { put("cursor", it) }
            put("locale", java.util.Locale.getDefault().toLanguageTag())
        }).jsonObject
        _live.value = reply["live"]?.jsonObject.orEmpty().mapValues { LiveChat.decode(it.value.jsonObject) }
        cursor = reply.getValue("cursor").jsonPrimitive.contentOrNull
        // A restored store starts a new sequence, so everything may differ. The first answer
        // names what changed moments ago, perhaps after a screen had begun to read.
        if (since != null && reply.getValue("reset").jsonPrimitive.boolean) return listOf(EVERYTHING)
        val topics = reply.getValue("topics").jsonArray.map { it.jsonPrimitive.content }
        return topics.takeIf { it.isNotEmpty() }
    }

    companion object {
        private const val EVERYTHING = "*"
        internal fun total(counts: Map<String, Long>, topics: Array<out String>): Long =
            (counts[EVERYTHING] ?: 0L) + topics.sumOf { counts[it] ?: 0L }
        private const val POLL_MS = 1_500L
        private const val RETRY_MS = 5_000L
        private const val STOP_MS = 2_000L
    }
}

@EntryPoint
@InstallIn(SingletonComponent::class)
internal interface CoreChangesEntryPoint { fun applicationRuntime(): AndroidApplicationRuntime }

@Composable
fun coreChanges(): CoreChanges {
    val context: Context = LocalContext.current.applicationContext
    return remember(context) {
        EntryPointAccessors.fromApplication(context, CoreChangesEntryPoint::class.java).applicationRuntime().changes
    }
}

/**
 * Runs [refresh] when one of [topics] changed while this screen was visible,
 * and once on return when it changed in between. The first load stays with the
 * screen. [refresh] must keep the current content until new data arrives.
 */
@Composable
fun OnCoreChange(vararg topics: String, refresh: () -> Unit) {
    val changes = coreChanges()
    val current by rememberUpdatedState(refresh)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var seen by rememberSaveable { mutableLongStateOf(CoreChanges.total(changes.versions.value, topics)) }
    LaunchedEffect(changes, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            changes.of(*topics).collect { version ->
                if (version != seen) {
                    seen = version
                    current()
                }
            }
        }
    }
}
