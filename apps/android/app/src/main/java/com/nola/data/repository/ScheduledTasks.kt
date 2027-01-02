// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.repository

import android.content.Context
import android.provider.Settings
import com.nola.core.AgentCoreNative
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.long
import com.nola.core.nonBlankExactStr
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.AndroidAutomationSpec
import com.nola.util.DiagnosticLog as Log
import dagger.hilt.android.qualifiers.ApplicationContext
import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import java.util.UUID
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

/** When a task runs. Core counts the days of a week from Sunday = 1. */
data class TaskSchedule(
    val frequency: String, val time: String? = null, val weekday: Int? = null, val cron: String? = null,
    val runAtMs: Long? = null, val timezone: String = ZoneId.systemDefault().id,
) {
    internal fun toJson(): JsonObject = buildJsonObject {
        val once = frequency == "once"
        put("frequency", frequency)
        // A task in the zone of the phone follows the phone when it travels.
        put("timezone", if (timezone == ZoneId.systemDefault().id) "local" else timezone)
        put("one_shot", once); put("oneShot", once)
        put("run_at_ms", runAtMs.takeIf { once }); put("runAtMs", runAtMs.takeIf { once })
        put("time", time); put("weekday", weekday.takeIf { frequency == "weekly" }); put("cron", cron.takeIf { frequency == "custom_cron" })
    }
}

internal fun isValidCron(expression: String): Boolean = expression.isNotBlank() && AgentCoreNative.isLoaded &&
    AgentCoreNative.nativeAutomationPlan(buildJsonObject { put("frequency", "custom_cron"); put("cron", expression.trim()) }.toString().encodeToByteArray())
        ?.let { Json.parseToJsonElement(it.decodeToString()).jsonObject["next_run_ms"] as? JsonPrimitive }?.longOrNull != null

/** How the last run of a task went, in the words of Core. */
data class TaskRun(val status: String, val statusText: String, val previewText: String?, val atMs: Long?) {
    val running: Boolean get() = status == "running"
    val wentWrong: Boolean get() = status in setOf("failed", "blocked", "incomplete")
}

/** A scheduled task of this phone. Core keeps it, and knows when it is due and what came of it. */
data class ScheduledTask(
    val id: String, val revision: Long, val name: String, val prompt: String, val enabled: Boolean,
    val schedule: TaskSchedule, val scheduleText: String,
    /** A data source of this phone that the task may read. */
    val sourceId: String?,
    /** A page that an earlier version of the editor asked for. The phone reads it before the run. */
    val url: String,
    /** The time at which it should have run while the phone slept. */
    val dueAtMs: Long?,
    val nextAtMs: Long?,
    val lastRun: TaskRun?,
    private val format: String,
) {
    /** It was for one time, and that time has passed. */
    val isOver: Boolean get() = schedule.frequency == "once" && (schedule.runAtMs ?: 0L) <= System.currentTimeMillis()

    internal fun references(): List<Pair<String, String>> = references(id, sourceId, url)

    internal fun formatWith(source: String?): String = if (source != null) SOURCE_FORMAT else format.takeUnless { it == SOURCE_FORMAT } ?: "agent"

    companion object {
        private const val SOURCE_FORMAT = "data_source"
        internal const val HOST = "android-device:"

        internal fun references(id: String, sourceId: String?, url: String): List<Pair<String, String>> = when {
            sourceId != null -> listOf("personal_data" to "data_source:$sourceId")
            url.isNotBlank() -> listOf("web_source" to "scheduled_source:$id")
            else -> emptyList()
        }

        internal fun decode(record: JsonObject): ScheduledTask? {
            val view = record.obj("view") ?: return null
            val format = view.str("format") ?: return null
            // A library that came from a computer can hold scripts and tasks of other devices. A task from a chat names no device.
            val spec = record.obj("execution_spec")?.obj("spec")
            if (format in setOf("script", "webhook")) return null
            if (if (spec == null) format != "agent" else spec.obj("execution_scope")?.str("host_id")?.startsWith(HOST) != true) return null
            val zone = view.str("timezone")?.takeUnless { it.equals("local", true) } ?: ZoneId.systemDefault().id
            val address = record.str("url").orEmpty().trim()
            return ScheduledTask(
                id = record.nonBlankExactStr("id") ?: return null, revision = record.long("revision") ?: 1L,
                name = view.str("name").orEmpty(), prompt = view.str("userPrompt").orEmpty(),
                enabled = (view["enabled"] as? JsonPrimitive)?.booleanOrNull ?: true,
                schedule = TaskSchedule(view.str("frequency") ?: "manual", view.str("time"), view.long("weekday")?.toInt(), view.str("cron"), view.long("run_at_ms"), zone),
                scheduleText = view.str("scheduleText").orEmpty(),
                sourceId = address.takeIf { format == SOURCE_FORMAT && it.isNotEmpty() }, url = address.takeIf { format != SOURCE_FORMAT }.orEmpty(),
                dueAtMs = view.long("overdue_at_ms"), nextAtMs = view.long("next_scheduled_at_ms"),
                lastRun = view.obj("latestResult")?.let { run ->
                    TaskRun(run.str("status").orEmpty(), run.str("statusText").orEmpty(), run.str("previewText"),
                        run.str("createdAt")?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() })
                },
                format = format,
            )
        }
    }
}

@Singleton
class ScheduledTasks @Inject constructor(
    private val runtime: AndroidApplicationRuntime, @ApplicationContext private val context: Context,
) {
    private val host by lazy {
        val device = Settings.Secure.getString(context.contentResolver, Settings.Secure.ANDROID_ID)?.trim()
        check(!device.isNullOrEmpty()) { "Automation needs an identified local Host" }
        ScheduledTask.HOST + device
    }

    suspend fun list(): List<ScheduledTask> = withContext(Dispatchers.IO) {
        runtime.listAutomationDefinitions(ZoneId.systemDefault().id).mapNotNull { record ->
            // One unreadable task must not hide the others.
            runCatching { ScheduledTask.decode(record) }.onFailure { Log.w("ScheduledTasks", "A task could not be read", it) }.getOrNull()
        }
    }

    /** What the agent is told and may read in one run. */
    fun spec(task: ScheduledTask): AndroidAutomationSpec = spec(task.prompt, task.references())

    private fun spec(prompt: String, references: List<Pair<String, String>>): AndroidAutomationSpec {
        // A task about a source may leave the words to Nola.
        val words = prompt.ifBlank { "Read the source of this task and summarize it briefly in ${Locale.getDefault().toLanguageTag()}. Report only facts supported by the source." }
        return AndroidAutomationSpec(words, host, AndroidAgentPermissionMode.Cautious.wireValue, references, emptyList())
    }

    /** Writes a new task, or what was changed of one. It fails when somebody else changed it meanwhile. */
    suspend fun save(task: ScheduledTask?, name: String, prompt: String, schedule: TaskSchedule, sourceId: String?, url: String) = withContext(Dispatchers.IO) {
        val id = task?.id ?: UUID.randomUUID().toString()
        runtime.saveAutomationDefinition(id, task?.revision, buildJsonObject {
            put("name", name); put("userPrompt", prompt)
            put("format", task?.formatWith(sourceId) ?: if (sourceId != null) "data_source" else "agent"); put("url", sourceId ?: url)
            put("schedule_format", "nola.android.scheduled_action.v1"); put("metadata_json", JsonNull)
            put("execution_spec", buildJsonObject { put("kind", "agent"); put("spec", spec(prompt, ScheduledTask.references(id, sourceId, url)).toJson()) })
            if (task?.schedule != schedule) {
                schedule.toJson().forEach { (key, value) -> put(key, value) }
                // A task for one time was switched off when it was done.
                if (task == null || schedule.frequency == "once") put("enabled", true)
            }
        })
    }

    suspend fun setEnabled(id: String, enabled: Boolean) = withContext(Dispatchers.IO) { runtime.setAutomationEnabled(id, enabled) }

    suspend fun delete(id: String) = withContext(Dispatchers.IO) { runtime.deleteAutomationDefinition(id) }
}
