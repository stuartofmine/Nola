package com.nola.data.repository

import com.nola.data.local.db.dao.ExecutionResultDao
import com.nola.data.local.db.dao.ScheduledActionDao
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import javax.inject.Inject
import javax.inject.Singleton
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.AndroidAutomationSpec
import com.nola.core.AndroidAgentPermissionMode
import android.content.Context
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.serialization.json.buildJsonObject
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
    @ApplicationContext private val context: Context,
) : ScheduledActionRepository {

    override fun observeAll() = actionDao.observeAll()
    override fun observeLatestPerAction() = resultDao.observeLatestPerAction()
    override suspend fun getAll(): List<ScheduledActionEntity> = withContext(Dispatchers.IO) {
        syncFromCoreDefinitions()
        actionDao.getAll()
    }
    override suspend fun getById(id: String): ScheduledActionEntity? = withContext(Dispatchers.IO) {
        syncFromCoreDefinitions()
        actionDao.getById(id)
    }
    private val definitionWrites = kotlinx.coroutines.sync.Mutex()

    /**
     * Reconcile Android's local Room cache with authoritative Rust Core automation definitions
     * so automations created, edited, toggled, or deleted on other surfaces converge cleanly.
     */
    private suspend fun syncFromCoreDefinitions() {
        val coreDefs = runCatching { applicationRuntime.listAutomationDefinitions() }.getOrNull() ?: return
        if (coreDefs.isEmpty()) return
        val existingById = actionDao.getAll().associateBy { it.id }
        val activeCoreIds = mutableSetOf<String>()
        for (def in coreDefs) {
            val deletedAt = def["deleted_at_ms"]
            if (deletedAt != null && deletedAt !is kotlinx.serialization.json.JsonNull) continue
            val id = (def["id"] as? kotlinx.serialization.json.JsonPrimitive)?.content?.takeIf { it.isNotBlank() } ?: continue
            activeCoreIds += id
            val name = (def["name"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: continue
            val enabled = (def["enabled"] as? kotlinx.serialization.json.JsonPrimitive)?.content?.toBooleanStrictOrNull() ?: true
            val metaStr = (def["metadata_json"] as? kotlinx.serialization.json.JsonPrimitive)?.content
            val meta = metaStr?.let { runCatching { kotlinx.serialization.json.Json.parseToJsonElement(it) as? kotlinx.serialization.json.JsonObject }.getOrNull() }
            val specObj = ((def["execution_spec"] as? kotlinx.serialization.json.JsonObject)?.get("spec") as? kotlinx.serialization.json.JsonObject)
            val prompt = (specObj?.get("prompt") as? kotlinx.serialization.json.JsonPrimitive)?.content
            val existing = existingById[id]
            val synced = ScheduledActionEntity(
                id = id,
                localUserId = existing?.localUserId ?: "local",
                name = name,
                url = (meta?.get("url") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.url.orEmpty(),
                format = (meta?.get("format") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.format ?: "briefing",
                scheduleFrequency = (meta?.get("frequency") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.scheduleFrequency ?: "daily",
                scheduledTimeIso = (meta?.get("scheduled_time") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.scheduledTimeIso ?: "09:00",
                scheduledWeekday = (meta?.get("weekday") as? kotlinx.serialization.json.JsonPrimitive)?.content?.toIntOrNull() ?: existing?.scheduledWeekday ?: 1,
                timezone = (meta?.get("timezone") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.timezone ?: java.util.TimeZone.getDefault().id,
                cron = (meta?.get("cron") as? kotlinx.serialization.json.JsonPrimitive)?.content ?: existing?.cron,
                userPrompt = prompt ?: existing?.userPrompt,
                enabled = enabled,
                createdAt = (def["created_at_ms"] as? kotlinx.serialization.json.JsonPrimitive)?.content?.toLongOrNull() ?: existing?.createdAt ?: System.currentTimeMillis(),
                notifyChannelId = (meta?.get("notify_channel_id") as? kotlinx.serialization.json.JsonPrimitive)?.content
                    ?: (meta?.get("notifyChannelId") as? kotlinx.serialization.json.JsonPrimitive)?.content
                    ?: existing?.notifyChannelId,
            )
            if (existing != synced) actionDao.upsert(synced)
        }
        for (staleId in existingById.keys - activeCoreIds) {
            actionDao.deleteById(staleId)
        }
    }

    override suspend fun create(action: ScheduledActionEntity) = definitionWrites.withLock { save(action) }

    private suspend fun save(action: ScheduledActionEntity, expectedRevision: Long? = null) = withContext(Dispatchers.IO) {
        val host = com.nola.core.AndroidAgentPermissionBroker(context).runtimeIdentity("automation-definition").hostId
            ?: error("Automation needs an identified local Host")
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
        }, AndroidAutomationSpec(requireNotNull(action.userPrompt).trim(), host, AndroidAgentPermissionMode.Cautious.wireValue,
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
