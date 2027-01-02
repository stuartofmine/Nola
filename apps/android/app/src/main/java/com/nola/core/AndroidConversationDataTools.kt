// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import android.Manifest
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.provider.CalendarContract.Instances
import android.provider.CalendarContract.Reminders
import android.provider.ContactsContract.CommonDataKinds as Fields
import android.provider.ContactsContract.Data
import androidx.core.content.ContextCompat
import com.nola.R
import com.nola.data.health.AndroidHealthDataSource
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.AndroidAutomationSpec
import com.nola.data.local.hasAndroidReader
import com.nola.data.repository.AndroidDataSourceRepository
import com.nola.domain.model.ANDROID_HEALTH_DATA_SOURCE_ID
import dagger.hilt.android.qualifiers.ApplicationContext
import java.time.Instant
import java.time.LocalDate
import javax.inject.Inject
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

/** Core owns the catalog and authorization. Only Android reads its platform providers and cache. */
class AndroidConversationDataTools @Inject constructor(
    @ApplicationContext private val context: Context,
    private val runtime: AndroidApplicationRuntime,
    private val health: AndroidHealthDataSource,
    private val repository: AndroidDataSourceRepository,
) {
    companion object {
        const val CONTACTS = "system:contacts"
        const val CALENDARS = "system:calendars"
        const val REMINDERS = "system:reminders"
        const val CAPABILITY = "data_sources"
        internal const val CUSTOM = "data_source_query"
        private const val EVENTS = "device_search_calendar_events"
        private const val HEALTH = "device_read_health"
        private const val PEOPLE = "device_search_contacts"
        private const val ALERTS = "device_search_reminders"
        val permissions = mapOf(CONTACTS to Manifest.permission.READ_CONTACTS,
            CALENDARS to Manifest.permission.READ_CALENDAR, REMINDERS to Manifest.permission.READ_CALENDAR)
        val names = setOf(PEOPLE, EVENTS, ALERTS, HEALTH, CUSTOM)
        internal const val LEGACY_CALENDAR = EVENTS

        internal fun advertisedSources(tools: List<JsonObject>): Map<String, Set<String>> = tools.associate { tool ->
            tool.getValue("name").jsonPrimitive.content to tool.getValue("source_ids").jsonArray.mapTo(mutableSetOf()) {
                it.jsonPrimitive.content
            }
        }
    }

    data class Result(val output: JsonObject, val summary: String, val code: String? = null) {
        val error get() = code != null
    }

    private fun permitted(id: String) = permissions[id]?.let {
        ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED
    } ?: false

    private suspend fun project(
        owner: String, model: String?, hostId: String?, tool: String? = null, arguments: JsonObject? = null,
        advertised: Set<String>? = null, capabilities: Set<String> = emptySet(),
    ): JsonObject {
        val available = if (advertised?.isEmpty() == true) emptySet() else buildSet<String> {
            permissions.keys.filterTo(this, ::permitted)
            if (health.hasReadPermission()) add(ANDROID_HEALTH_DATA_SOURCE_ID)
            for (source in repository.sourceMetadata()) if (source.hasAndroidReader()) add(source.id)
        }
        return runtime.executeQuery(buildJsonObject {
            put("type", "data_source")
            putJsonObject("command") {
                put("type", "device_tools")
                putJsonObject("input") {
                    put("conversation_id", owner)
                    put("platform", "android")
                    val offered = advertised?.let { available.intersect(it) } ?: available
                    put("available", JsonArray(offered.sorted().map(::JsonPrimitive)))
                    model?.let { put("model", it) }
                    hostId?.let { require(it.isNotBlank()); put("host_id", it) }
                    if (capabilities.isNotEmpty()) put("capabilities", JsonArray(capabilities.sorted().map(::JsonPrimitive)))
                    if (tool != null) putJsonObject("call") {
                        put("name", tool)
                        put("arguments", requireNotNull(arguments))
                    }
                }
            }
        }).jsonObject
    }

    internal suspend fun schemas(
        owner: String, model: String?, hostId: String? = null, enabled: Boolean = true, automation: AndroidAutomationSpec? = null,
    ): List<JsonObject> = withContext(Dispatchers.IO) {
        // A saved personal-data reference limits this run's offer. The binding itself grants no access.
        val required = automation?.contextRefs.orEmpty().filter { it.first == "personal_data" }
            .mapTo(mutableSetOf()) { it.second.removePrefix("data_source:") }
        val tools = if (enabled) {
            project(owner, model, hostId, advertised = required.takeIf { it.isNotEmpty() })
                .getValue("tools").jsonArray.map { it.jsonObject }
        } else emptyList()
        if (required.isNotEmpty()) {
            check(advertisedSources(tools)[CUSTOM] == required) { context.getString(R.string.scheduled_source_unavailable) }
        }
        tools
    }

    /** All that this phone offers to the chat [owner] on the computer [hostId], with its data [sources] or without. */
    internal suspend fun offers(owner: String, hostId: String, capabilities: Set<String>, sources: Boolean): List<JsonObject> = withContext(Dispatchers.IO) {
        project(owner, null, hostId, advertised = if (sources) null else emptySet(), capabilities = capabilities).getValue("tools").jsonArray.map { it.jsonObject }
    }

    suspend fun call(
        owner: String, model: String?, tool: String, args: JsonObject, hostId: String? = null,
        advertised: Set<String>? = null, stillAllowed: suspend () -> Boolean = { true },
    ): Result = withContext(Dispatchers.IO) {
        fun denied(code: String) = Result(JsonObject(emptyMap()), context.getString(R.string.data_sources_status_unavailable), code)
        var readStarted = false
        try {
            if (advertised?.isEmpty() == true || hostId != null && advertised == null) return@withContext denied("source_unavailable")
            val approved = project(owner, model, hostId, tool, args, advertised)
            val arguments = approved.getValue("arguments").jsonObject
            if (!stillAllowed()) return@withContext denied("source_revoked")
            readStarted = true
            var readRevision: Long? = null
            val result = withTimeoutOrNull(30_000) {
                when (tool) {
                    HEALTH -> readHealth(arguments)
                    PEOPLE -> contacts(Query(arguments))
                    EVENTS, ALERTS -> calendar(Query(arguments), tool == ALERTS)
                    CUSTOM -> approved["output"]?.jsonObject ?: run {
                        val id = arguments.getValue("source_id").jsonPrimitive.content
                        val source = repository.readSource(owner, model, id)
                        readRevision = checkNotNull(source.canonicalRevision)
                        val query = Query(arguments)
                        query.page(source.cachedContent.lineSequence().flatMap { it.chunked(800) }
                            .filter(query::matches).map { buildJsonObject { put("content", it) } })
                    }
                    else -> error("unknown_source")
                }
            } ?: return@withContext denied("source_timeout")
            ensureActive()
            val confirmed = project(owner, model, hostId, tool, args, advertised)
            if (confirmed["arguments"] != arguments || !stillAllowed()) return@withContext denied("source_revoked")
            readRevision?.let { revision ->
                val id = arguments.getValue("source_id").jsonPrimitive.content
                if (repository.sourceMetadata().none { it.id == id && it.canonicalRevision == revision }) {
                    return@withContext denied("source_revoked")
                }
                // For a local turn the Core proxy records use after accepting the reply.
                if (hostId != null) repository.recordUsage(listOf(id), owner, model)
            }
            // The list can change while this request is in flight. Never send a stale name.
            val output = if (approved.containsKey("output")) confirmed.getValue("output").jsonObject else result
            val label = when (tool) {
                HEALTH -> R.string.data_health_connect
                EVENTS -> R.string.notifications_source_calendar
                ALERTS -> R.string.chat_calendar_reminders
                PEOPLE -> R.string.notifications_source_contact
                else -> R.string.chat_access_sources
            }
            Result(output, context.getString(label))
        } catch (e: CancellationException) { throw e }
        catch (e: AndroidApplicationRuntime.RejectedMutation) {
            denied(when (e.code) {
                "invalid_argument" -> "invalid_source_arguments"
                "permission_denied" -> if (readStarted) "source_revoked" else "source_unavailable"
                else -> "source_read_failed"
            })
        }
        catch (_: IllegalArgumentException) { denied("invalid_source_arguments") }
        catch (_: Exception) { denied("source_read_failed") }
    }

    private class Query(val args: JsonObject) {
        val text = args["query"]?.jsonPrimitive?.content?.trim().orEmpty()
        val offset = args["offset"]?.jsonPrimitive?.int ?: 0
        val limit = args["limit"]?.jsonPrimitive?.int ?: 10
        fun matches(value: String) = value.contains(text, ignoreCase = true)
        fun page(items: Sequence<JsonObject>, key: String = "items"): JsonObject {
            val rows = items.drop(offset).take(limit + 1).toList()
            return buildJsonObject {
                put(key, JsonArray(rows.take(limit)))
                put("truncated", rows.size > limit)
                if (rows.size > limit) put("next_offset", offset + limit)
            }
        }
    }

    private suspend fun readHealth(args: JsonObject): JsonObject {
        val today = LocalDate.now()
        fun day(key: String): LocalDate {
            val raw = args.getValue(key).jsonPrimitive.content
            return when {
                raw == "today" -> today
                raw.startsWith("-") && raw.endsWith("d") -> today.minusDays(raw.drop(1).dropLast(1).toLong())
                else -> LocalDate.parse(raw)
            }
        }
        val metrics = args.getValue("metrics").jsonArray.mapTo(mutableSetOf()) { it.jsonPrimitive.content }
        return health.query(metrics, day("start_date"), day("end_date"))
    }

    private fun contacts(query: Query): JsonObject {
        val month = query.args["birthday_month"]?.jsonPrimitive?.int
        val types = mapOf(Fields.Phone.CONTENT_ITEM_TYPE to "phones", Fields.Email.CONTENT_ITEM_TYPE to "emails",
            Fields.Organization.CONTENT_ITEM_TYPE to "organization", Fields.Event.CONTENT_ITEM_TYPE to "birthday",
            Fields.StructuredName.CONTENT_ITEM_TYPE to "name")
        val projection = arrayOf(Data.CONTACT_ID, Data.DISPLAY_NAME, Data.MIMETYPE, Data.DATA1, Data.DATA2)
        val cursor = checkNotNull(context.contentResolver.query(Data.CONTENT_URI, projection,
            "${Data.MIMETYPE} IN (?,?,?,?,?)", types.keys.toTypedArray(), Data.CONTACT_ID + " ASC"))
        return cursor.use {
            query.page(sequence {
                while (cursor.moveToNext()) {
                    val id = cursor.getLong(0)
                    val fields = mutableMapOf("name" to cursor.getString(1).orEmpty().take(160))
                    do {
                        val key = types[cursor.getString(2)]
                        if (key == null || key == "name") continue
                        if (key == "birthday" && cursor.getInt(4) != Fields.Event.TYPE_BIRTHDAY) continue
                        val value = cursor.getString(3).orEmpty().let { if (key == "birthday") it.takeLast(5) else it }
                        fields[key] = listOfNotNull(fields[key], value).joinToString(", ").take(360)
                    } while (cursor.moveToNext() && cursor.getLong(0) == id)
                    cursor.moveToPrevious()
                    if (month != null && fields["birthday"]?.take(2)?.toIntOrNull() != month) continue
                    if (fields.values.any(query::matches)) yield(JsonObject(fields.mapValues { JsonPrimitive(it.value) }))
                }
            })
        }
    }

    private fun calendar(query: Query, alerts: Boolean): JsonObject {
        fun instant(key: String) = query.args[key + "_iso"]?.jsonPrimitive?.content?.let(Instant::parse)
            ?: query.args[key + "_ms"]?.jsonPrimitive?.long?.let(Instant::ofEpochMilli)
        val start = instant("start") ?: Instant.now()
        val end = instant("end") ?: start.plusSeconds(if (alerts) 604800 else 86400)
        // Only Android knows the instant used when the caller omitted the start.
        if ("start_ms" !in query.args && "start_iso" !in query.args) {
            require(end > start && end <= start.plusSeconds(31L * 86400))
        }
        val uri = Instances.CONTENT_URI.buildUpon().apply {
            ContentUris.appendId(this, start.toEpochMilli())
            ContentUris.appendId(this, end.toEpochMilli())
        }.build()
        val projection = arrayOf(Instances.EVENT_ID, Instances.TITLE, Instances.BEGIN, Instances.END, Instances.ALL_DAY,
            Instances.CALENDAR_DISPLAY_NAME, Instances.EVENT_LOCATION, Instances.DESCRIPTION, Instances.HAS_ALARM)
        val cursor = checkNotNull(context.contentResolver.query(uri, projection, null, null, "${Instances.BEGIN} ASC, ${Instances.EVENT_ID} ASC"))
        return cursor.use {
            query.page(sequence {
                while (cursor.moveToNext()) {
                    if (alerts && cursor.getInt(8) == 0) continue
                    if (listOf(1, 5, 6, 7).none { query.matches(cursor.getString(it).orEmpty()) }) continue
                    val id = cursor.getLong(0)
                    val minutes = if (alerts) Reminders.query(context.contentResolver, id, arrayOf(Reminders.MINUTES))?.use { reminders ->
                        buildList { while (reminders.moveToNext()) add(JsonPrimitive(reminders.getInt(0))) }
                    }.orEmpty() else emptyList()
                    if (alerts && minutes.isEmpty()) continue
                    yield(buildJsonObject {
                        put("id", id.toString())
                        put("title", cursor.getString(1).orEmpty().take(200))
                        put("start_iso", Instant.ofEpochMilli(cursor.getLong(2)).toString())
                        put("end_iso", Instant.ofEpochMilli(cursor.getLong(3)).toString())
                        put("all_day", cursor.getInt(4) != 0)
                        put("calendar", cursor.getString(5).orEmpty().take(100))
                        put("location", cursor.getString(6).orEmpty().take(120))
                        if (alerts) put("minutes_before", JsonArray(minutes))
                        else put("notes", cursor.getString(7).orEmpty().take(400))
                    })
                }
            }, if (alerts) "items" else "events")
        }
    }
}
