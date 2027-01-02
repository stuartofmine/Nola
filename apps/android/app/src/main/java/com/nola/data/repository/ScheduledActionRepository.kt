package com.nola.data.repository

import com.nola.data.local.db.dao.ExecutionResultDao
import com.nola.data.local.db.dao.ScheduledActionDao
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import javax.inject.Inject
import javax.inject.Singleton
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.AndroidAutomationSpec
import com.nola.core.AndroidAgentPermissionMode
import com.nola.core.nonBlankExactStr
import android.content.Context
import dagger.hilt.android.qualifiers.ApplicationContext
import com.nola.util.DiagnosticLog as Log
import com.nola.work.ScheduledActionScheduler
import com.nola.work.onceTarget
import com.nola.work.parseScheduleClock
import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

internal val ScheduledActionEntity.usesRegisteredSource: Boolean get() = format.equals("data_source", true)

// Android's registered sources are device-local references. Keep the existing
// execution spec contract and namespace them separately from built-in sources.
internal fun ScheduledActionEntity.sourceReferences(): List<Pair<String, String>> = when {
    usesRegisteredSource -> {
        require(url.isNotBlank())
        listOf("personal_data" to "data_source:$url")
    }
    url.isBlank() -> emptyList()
    else -> listOf("web_source" to "scheduled_source:$id")
}

interface ScheduledActionRepository {
    fun observeAll(): Flow<List<ScheduledActionEntity>>
    suspend fun sync()
    fun observeLatestPerAction(): Flow<List<ExecutionResultEntity>>
    suspend fun getAll(): List<ScheduledActionEntity>
    suspend fun getById(id: String): ScheduledActionEntity?
    suspend fun create(action: ScheduledActionEntity)
    suspend fun delete(id: String)
    suspend fun setEnabled(id: String, enabled: Boolean)
    suspend fun getResult(id: String): ExecutionResultEntity?
    suspend fun disableCompletedOccurrence(action: ScheduledActionEntity, definitionRevision: Long)
    suspend fun getResults(actionId: String): List<ExecutionResultEntity>
    suspend fun getRecentResults(limit: Int = 50): List<ExecutionResultEntity>
    fun observeRecentResults(limit: Int = 50): Flow<List<ExecutionResultEntity>>
    suspend fun recordResult(result: ExecutionResultEntity)
}

@Singleton
class ScheduledActionRepositoryImpl @Inject constructor(
    private val actionDao: ScheduledActionDao,
    private val resultDao: ExecutionResultDao,
    private val applicationRuntime: AndroidApplicationRuntime,
    private val scheduler: ScheduledActionScheduler,
    @ApplicationContext private val context: Context,
) : ScheduledActionRepository {

    override fun observeAll() = actionDao.observeAll()
    override fun observeLatestPerAction() = resultDao.observeLatestPerAction()
    override suspend fun getAll(): List<ScheduledActionEntity> = withContext(Dispatchers.IO) {
        sync()
        actionDao.getAll()
    }
    override suspend fun getById(id: String): ScheduledActionEntity? = withContext(Dispatchers.IO) {
        sync()
        actionDao.getById(id)
    }
    private val definitionWrites = Mutex()

    /**
     * Core owns automations. Room only holds the copy this app observes and
     * schedules, so every automation written elsewhere, such as from a chat,
     * passes through here before it is shown or run.
     */
    override suspend fun sync() = definitionWrites.withLock {
        withContext(Dispatchers.IO) {
            val definitions = applicationRuntime.listAutomationDefinitions().filter { (it["deleted_at_ms"] ?: JsonNull) == JsonNull }
            val cached = actionDao.getAll().associateBy { it.id }
            for (definition in definitions) try {
                val previous = cached[definition.nonBlankExactStr("id")]
                val action = definition.toScheduledAction(previous)
                val runnable = definition["execution_spec"] is JsonObject
                if (!runnable && action.format == "agent" && !action.userPrompt.isNullOrBlank()) {
                    // Written by the agent's tool, which knows no device. Bind it to this one.
                    save(action)
                    scheduler.follow(action)
                } else if (action != previous) {
                    actionDao.upsert(action)
                    if (runnable && action.enabled && previous?.enabled != true) scheduler.follow(action)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                // One unreadable definition must not hide the others.
                Log.w("ScheduledActions", "Automation definition could not be followed", error)
            }
            (cached.keys - definitions.mapNotNullTo(mutableSetOf()) { it.nonBlankExactStr("id") }).forEach { actionDao.deleteById(it) }
        }
    }

    override suspend fun create(action: ScheduledActionEntity) = definitionWrites.withLock { save(action) }

    private suspend fun save(action: ScheduledActionEntity, expectedRevision: Long? = null) = withContext(Dispatchers.IO) {
        val device = android.provider.Settings.Secure.getString(context.contentResolver, android.provider.Settings.Secure.ANDROID_ID)?.trim()
        check(!device.isNullOrEmpty()) { "Automation needs an identified local Host" }
        val host = "android-device:$device"
        val dataSourceBindings = action.sourceReferences()
        applicationRuntime.saveAutomationDefinition(action.id, action.name, action.enabled, buildJsonObject {
            put("url", action.url); put("format", action.format); put("frequency", action.scheduleFrequency)
            put("scheduled_time", action.scheduledTimeIso); put("weekday", action.scheduledWeekday)
            put("timezone", action.timezone)
            action.cron?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cron", it) }
            action.notifyChannelId?.trim()?.takeIf { it.isNotEmpty() }?.let {
                put("notify_channel_id", it)
                put("notifyChannelId", it)
            }
        }, action.coreSchedule(), AndroidAutomationSpec(requireNotNull(action.userPrompt).trim(), host, AndroidAgentPermissionMode.Cautious.wireValue,
            dataSourceBindings, emptyList()), expectedRevision)
        actionDao.upsert(action)
    }
    override suspend fun delete(id: String) = definitionWrites.withLock {
        withContext(Dispatchers.IO) {
            applicationRuntime.deleteAutomationDefinition(id)
            actionDao.deleteById(id)
        }
    }
    override suspend fun setEnabled(id: String, enabled: Boolean) = definitionWrites.withLock {
        val current = withContext(Dispatchers.IO) { actionDao.getById(id) } ?: error("Automation is missing")
        save(current.copy(enabled = enabled))
    }
    override suspend fun disableCompletedOccurrence(action: ScheduledActionEntity, definitionRevision: Long) {
        definitionWrites.withLock {
            withContext(Dispatchers.IO) {
                if (actionDao.getById(action.id) != action) return@withContext
                val definition = applicationRuntime.loadAutomationDefinition(action.id) ?: return@withContext
                if (definition.revision == definitionRevision) save(action.copy(enabled = false), definitionRevision)
                else if (!definition.enabled) actionDao.setEnabled(action.id, false)
            }
        }
    }
    override suspend fun getResult(id: String) = resultDao.getById(id)
    override suspend fun getResults(actionId: String): List<ExecutionResultEntity> = resultDao.getByActionId(actionId)
    override suspend fun getRecentResults(limit: Int): List<ExecutionResultEntity> = resultDao.getRecent(limit)
    override fun observeRecentResults(limit: Int): Flow<List<ExecutionResultEntity>> = resultDao.observeRecent(limit)
    override suspend fun recordResult(result: ExecutionResultEntity) = resultDao.upsert(result)
}

private fun JsonObject.scalar(key: String): JsonPrimitive? = (this[key] as? JsonPrimitive)?.takeIf { it != JsonNull }

/** The schedule in Core's own fields. Core counts weekdays from Sunday = 1, Android from Monday = 1. */
private fun ScheduledActionEntity.coreSchedule(): JsonObject = buildJsonObject {
    val once = scheduleFrequency == "once"
    put("format", if (format.equals("url", true)) "html" else format)
    put("url", url); put("frequency", scheduleFrequency); put("timezone", timezone)
    put("one_shot", once); put("oneShot", once)
    val runAt = if (once) onceTarget(this@coreSchedule)?.toInstant()?.toEpochMilli() else null
    put("run_at_ms", runAt); put("runAtMs", runAt)
    if (!once) parseScheduleClock(scheduledTimeIso)?.let { put("time", it.toString()) }
    if (scheduleFrequency == "weekly") scheduledWeekday?.let { put("weekday", it % 7 + 1) }
    if (scheduleFrequency == "custom_cron") cron?.trim()?.let { put("cron", it) }
}

/** Reads this device's own metadata when it wrote the definition, otherwise Core's resolved view. */
private fun JsonObject.toScheduledAction(previous: ScheduledActionEntity?): ScheduledActionEntity {
    val view = getValue("view").jsonObject
    val meta = scalar("metadata_json")?.contentOrNull?.let { Json.parseToJsonElement(it).jsonObject } ?: JsonObject(emptyMap())
    val zone = (meta.scalar("timezone") ?: view.scalar("timezone"))?.content?.takeUnless { it.equals("local", true) } ?: ZoneId.systemDefault().id
    val runAt = view.scalar("run_at_ms")?.longOrNull
    val spec = (this["execution_spec"] as? JsonObject)?.get("spec") as? JsonObject
    return ScheduledActionEntity(
        id = requireNotNull(nonBlankExactStr("id")),
        localUserId = previous?.localUserId ?: "local",
        name = view.getValue("name").let { (it as JsonPrimitive).content },
        url = (meta.scalar("url") ?: view.scalar("url"))?.content.orEmpty(),
        format = (meta.scalar("format") ?: view.scalar("format"))?.content ?: "agent",
        scheduleFrequency = (meta.scalar("frequency") ?: view.scalar("frequency"))?.content ?: "daily",
        scheduledTimeIso = meta.scalar("scheduled_time")?.content
            ?: runAt?.let { Instant.ofEpochMilli(it).atZone(ZoneId.of(zone)).toOffsetDateTime().toString() }
            ?: view.scalar("time")?.content,
        scheduledWeekday = if ("weekday" in meta) meta.scalar("weekday")?.intOrNull else view.scalar("weekday")?.intOrNull?.let { (it + 5) % 7 + 1 },
        timezone = zone,
        cron = (if ("frequency" in meta) meta.scalar("cron") else view.scalar("cron"))?.content,
        userPrompt = (spec?.scalar("prompt") ?: view.scalar("userPrompt"))?.content,
        enabled = view.scalar("enabled")?.booleanOrNull ?: true,
        createdAt = scalar("created_at_ms")?.longOrNull ?: previous?.createdAt ?: scalar("updated_at_ms")?.longOrNull ?: 0L,
        notifyChannelId = (meta.scalar("notify_channel_id") ?: view.scalar("notifyChannelId"))?.content,
        backendSourceId = previous?.backendSourceId,
    )
}
