@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.net.Uri
import android.provider.CalendarContract
import android.system.Os
import androidx.core.content.ContextCompat
import com.nola.data.local.datastore.MemoryProfileDataStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.time.Instant
import java.time.ZoneId
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

data class AndroidAgentHostCallRequest(
    val callId: String,
    val toolName: String,
    val capability: String,
    val arguments: JsonObject,
    val grant: JsonObject?
)

data class AndroidAgentHostCallResult(
    val callId: String,
    val output: JsonElement,
    val isError: Boolean,
    val artifacts: JsonArray = JsonArray(emptyList())
)

class AndroidAgentHostExecutor(
    private val context: Context,
    private val memoryProfileDataStore: MemoryProfileDataStore,
) {
    internal suspend fun readableMcpServerIds(): Set<String> {
        val principal=memoryProfileDataStore.getOrCreateResourcePrincipalId()
        return memoryProfileDataStore.getSnapshot().mcpServers
            .filter { it.enabled && AndroidManagedResourceAccess.project(it,principal).canReadContent }
            .map { it.serverId }.toSet()
    }
    fun runtimeHandlerCapabilities(): Set<String> = AndroidAgentToolRegistry.capabilities
    fun runtimeHandlerIds(): Set<String> = AndroidAgentToolRegistry.handlerIds

    private fun requireAllowedByPlan(
        request: AndroidAgentHostCallRequest,
        plan: AgentCoreAndroidToolPlan,
    ) {
        require(plan.receiptIsValid()) { "The Core tool plan is expired or invalid" }
        require(plan.allows(request.toolName, request.capability, route = "device")) {
            "Tool execution is not present in the bound Core tool plan"
        }
    }
    companion object {
        private const val MAX_FILE_BYTES = 1_000_000
        private const val MAX_NETWORK_BYTES = 2_000_000
        private const val MAX_SKILL_BYTES = 256_000
    }


    suspend fun execute(
        request: AndroidAgentHostCallRequest,
        toolPlan: AgentCoreAndroidToolPlan,
        activatedPackageRefs: MutableSet<String> = mutableSetOf(),
    ): AndroidAgentHostCallResult =
        runCatching {
            requireAllowedByPlan(request, toolPlan)
            require(!request.toolName.startsWith("host.") && !request.toolName.startsWith("host_")) {
                "Host tools cannot execute in the Android device executor"
            }
            when {
                request.toolName == "web_search" -> AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = webSearch(request),
                    isError = false,
                )
                request.toolName == "web_fetch" -> AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = webFetch(request),
                    isError = false,
                )
                request.toolName in setOf("device_github_skill_find", "device_github_skill_install", "device_skill_read_resource") ->
                    githubSkill(request, activatedPackageRefs)
                request.toolName == "skill_invoke" -> invokeSkill(request, activatedPackageRefs)
                request.toolName == "memory_search" -> AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = searchMemory(request),
                    isError = false,
                )
                request.capability == "files_read" -> readScopedFile(request, toolPlan)
                request.capability == "files_write" -> writeScopedFile(request, toolPlan)
                request.capability == "clipboard" -> accessClipboard(request)
                request.capability == "location" -> currentLocation(request)
                request.capability == "calendar" -> accessCalendar(request)
                else -> error("Capability ${request.capability} has no Android host executor")
            }
        }.getOrElse { error ->
            if (error is kotlinx.coroutines.CancellationException) throw error
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject {
                    put("error", error.message ?: "Android host call failed")
                    put("capability", request.capability)
                    put("tool_name", request.toolName)
                },
                isError = true
            )
        }

    private suspend fun searchMemory(request: AndroidAgentHostCallRequest): JsonElement {
        require(request.arguments.keys.all { it == "query" || it == "limit" }) {
            "Personal memory search accepts only query and limit. Local conversation/workspace scopes are unavailable in this tool."
        }
        val query = request.arguments["query"]
            ?.jsonPrimitive
            ?.contentOrNull
            ?.trim()
            ?.takeIf(String::isNotEmpty)
            ?: error("memory_search requires query")
        val limit = request.arguments["limit"]
            ?.jsonPrimitive
            ?.contentOrNull
            ?.toIntOrNull()
            ?.coerceIn(1, 20)
            ?: 8
        val ranked = memoryProfileDataStore.recallProfileMemories(query, 50).map { Triple(0, it.confidence, it) }
        val records = ranked.mapNotNull { (_, _, memory) ->
            val retention = when (memory.retention.trim().lowercase()) {
                "persistent", "permanent" -> AgentCoreMemoryRetention(mode = "permanent")
                "session" -> AgentCoreMemoryRetention(mode = "session")
                "until_superseded" -> AgentCoreMemoryRetention(mode = "until_superseded")
                "expires_at" -> memory.expiresAt?.let {
                    AgentCoreMemoryRetention(
                        mode = "expires_at",
                        expiresAt = Instant.ofEpochMilli(it).toString(),
                    )
                }
                else -> null
            } ?: return@mapNotNull null
            AgentCoreMemoryRecord(
                id = memory.id,
                owner = memory.owner,
                namespace = when (memory.namespace) {
                    "global", "personal" -> AgentCoreMemoryNamespace(kind = "personal")
                    "workspace" -> AgentCoreMemoryNamespace(kind = "workspace")
                    "conversation" -> AgentCoreMemoryNamespace(kind = "conversation")
                    else -> AgentCoreMemoryNamespace(kind = "custom", name = memory.namespace)
                },
                scope = when (memory.scope) {
                    "turn" -> AgentCoreMemoryScope.TURN
                    "conversation" -> AgentCoreMemoryScope.CONVERSATION
                    else -> AgentCoreMemoryScope.GLOBAL
                },
                kind = when (memory.kind) {
                    "preference" -> AgentCoreMemoryKind.PREFERENCE
                    "identity" -> AgentCoreMemoryKind.IDENTITY
                    "decision" -> AgentCoreMemoryKind.DECISION
                    "project" -> AgentCoreMemoryKind.PROJECT
                    "feedback" -> AgentCoreMemoryKind.FEEDBACK
                    "reference" -> AgentCoreMemoryKind.REFERENCE
                    else -> AgentCoreMemoryKind.OTHER
                },
                content = memory.content,
                tags = memory.tags,
                confidence = memory.confidence.toFloat(),
                importance = 0.5f,
                sensitivity = memory.sensitivity,
                retention = retention,
                supersedes = memory.supersedes,
                provenance = AgentCoreMemoryProvenance(
                    kind = when (memory.provenanceKind) {
                        "explicit_user" -> AgentCoreMemoryProvenanceKind.EXPLICIT_USER
                        "agent_inference" -> AgentCoreMemoryProvenanceKind.AGENT_INFERENCE
                        "tool_result" -> AgentCoreMemoryProvenanceKind.TOOL_RESULT
                        "imported" -> AgentCoreMemoryProvenanceKind.IMPORTED
                        "synced" -> AgentCoreMemoryProvenanceKind.SYNCED
                        else -> AgentCoreMemoryProvenanceKind.OTHER
                    },
                    source = memory.sourceReference?.takeIf(String::isNotBlank)
                        ?: "android://memory/${memory.id}",
                    observedAt = memory.observedAt?.let { Instant.ofEpochMilli(it).toString() },
                ),
            )
        }
        val plan = checkNotNull(AgentCoreMemorySelection.select(
            AgentCoreMemorySelectionInput(
                policy = AgentCoreMemoryPolicy(
                    longTermEnabled = true,
                    automaticExtractionEnabled = true,
                    searchLimit = limit,
                    minimumConfidence = 0.5f,
                    maximumAgeDays = 365,
                ),
                records = records,
                mode = AgentCoreMemoryRecallMode.ON_DEMAND,
                allowedNamespaces = records.map { it.namespace }.distinct(),
                includeSessionRetention = false,
                now = Instant.now().toString(),
            )
        )) { "The memory engine is unavailable. Rebuild or update Nola before retrying." }
        return buildJsonObject {
            put("type", "memory_search_result")
            put("query", query)
            put("matches", buildJsonArray {
                plan.selected.forEach { selected ->
                    add(buildJsonObject {
                        put("memory_id", selected.record.id)
                        put("content", selected.record.content)
                        put("kind", selected.record.kind.name.lowercase())
                        put("source", selected.record.provenance.source)
                        put(
                            "requires_current_state_verification",
                            selected.requiresCurrentStateVerification,
                        )
                    })
                }
            })
            put("plan_digest", plan.planDigest)
        }
    }

    private suspend fun packageRequest(operation: String, vararg arguments: Pair<String, String>): JsonObject =
        withContext(Dispatchers.IO) {
            val body = buildJsonObject {
                put("operation", operation)
                arguments.forEach { (key, value) -> put(key, value) }
            }
            val result = requireNotNull(AgentCoreNative.nativeGithubSkillPackage(
                memoryProfileDataStore.githubSkillPackages.absolutePath.encodeToByteArray(),
                body.toString().encodeToByteArray(),
            )) { "The GitHub Skill package service is unavailable" }
            val response = Json.parseToJsonElement(result.decodeToString()).jsonObject
            check(response["ok"]?.jsonPrimitive?.content == "true") {
                response["error"]?.jsonPrimitive?.contentOrNull ?: "GitHub Skill package request failed"
            }
            response.getValue("value").jsonObject
        }

    private suspend fun enabledSkill(id: String): com.nola.domain.model.UploadedContent {
        val principal = memoryProfileDataStore.getOrCreateResourcePrincipalId()
        val skills = memoryProfileDataStore.skills().filter {
            it.enabled && it.content.isNotBlank() && AndroidManagedResourceAccess.canReadContent(it, principal)
        }
        return skills.singleOrNull { it.resourceId == id } ?: skills.singleOrNull { it.name.trim() == id }
            ?: error("Unknown, disabled, or ambiguous Skill: $id")
    }

    private suspend fun githubSkill(
        request: AndroidAgentHostCallRequest,
        activatedPackageRefs: Set<String>,
    ): AndroidAgentHostCallResult {
        fun arg(key: String): String = requireNotNull(request.arguments.text(key)?.takeIf { it.isNotBlank() }) {
            "Missing $key"
        }
        val result = when (request.toolName) {
            "device_github_skill_find" -> packageRequest("find", "query" to arg("query"))
            "device_github_skill_install" -> {
                val prepared = packageRequest("prepare", "url" to arg("url"))
                if (prepared["status"]?.jsonPrimitive?.content == "prepared") {
                    memoryProfileDataStore.registerGithubSkill(prepared)
                    buildJsonObject {
                        put("status", "installed")
                        put("id", prepared.getValue("id"))
                        put("enabled", true)
                        put("source_url", prepared.getValue("source_url"))
                    }
                } else prepared
            }
            else -> {
                val skill = enabledSkill(arg("skill"))
                val reference = requireNotNull(skill.canonicalSkillRecord?.get("instructions_ref")?.jsonPrimitive?.content)
                require(reference.startsWith("nola://github-skills/")) { "This Skill has no installed GitHub package" }
                require(reference in activatedPackageRefs) { "Invoke this Skill before reading its files" }
                val result = packageRequest("read", "instructions_ref" to reference, "path" to arg("path"))
                require(enabledSkill(arg("skill")).canonicalSkillRecord?.get("instructions_ref") == JsonPrimitive(reference)) {
                    "Skill changed while reading the package"
                }
                result
            }
        }
        return AndroidAgentHostCallResult(request.callId, result, false)
    }

    private suspend fun invokeSkill(
        request: AndroidAgentHostCallRequest,
        activatedPackageRefs: MutableSet<String>,
    ): AndroidAgentHostCallResult {
        val skillId = request.arguments.text("skill")?.trim().orEmpty()
        require(skillId.isNotEmpty()) { "A Skill invocation requires an exact advertised name" }
        val matched = enabledSkill(skillId)
        val reference = matched.canonicalSkillRecord?.get("instructions_ref")?.jsonPrimitive?.contentOrNull
        val packageInfo = reference?.takeIf { it.startsWith("nola://github-skills/") }?.let {
            packageRequest("resolve", "instructions_ref" to it)
        }
        val instructions = matched.content
        val bytes = instructions.encodeToByteArray()
        require(bytes.size <= MAX_SKILL_BYTES) { "Skill instructions exceed the Android size limit" }
        val version = matched.version?.trim()?.takeIf(String::isNotEmpty) ?: "local"
        val canonicalId = matched.resourceId?.trim()?.takeIf(String::isNotEmpty) ?: skillId
        val encodedId = Uri.encode(canonicalId)
        val encodedVersion = Uri.encode(version)
        val activation = request.arguments.text("activation")
            ?.trim()
            ?.takeIf { it == "session" }
            ?: "turn"
        val payload = buildJsonObject {
            put("type", "invoked_skill")
            put("skill_id", canonicalId)
            put("name", matched.name)
            put("display_name", matched.name)
            put("summary", matched.description)
            put("version", version)
            put("instructions_ref", if (packageInfo == null) "skill://$encodedId/$encodedVersion/SKILL.md" else reference)
            put("base_directory", packageInfo?.get("base_directory") ?: JsonPrimitive("android://skills/$encodedId"))
            if (packageInfo != null) {
                put("_nola_execution_context", buildJsonObject {
                    put("resource_reader", "device_skill_read_resource")
                    put("skill", canonicalId)
                    put("path_base", "Pass paths relative to this Skill directory, including shared files referenced by its manifest.")
                })
            }
            put("mode", "inline")
            put("budget", buildJsonObject {
                put("max_model_turns", 8)
                put("max_tool_calls", 32)
                put("max_elapsed_millis", 300_000)
            })
            put("arguments", request.arguments["args"] ?: JsonObject(emptyMap()))
            put("instructions", instructions)
            put("required_tools", JsonArray(matched.requiredTools.map { toolName ->
                buildJsonObject {
                    put("provider", "builtin")
                    put("tool_name", toolName)
                }
            }))
            put("validation_steps", JsonArray(matched.validationSteps.map(::JsonPrimitive)))
            put("activation", activation)
        }
        if (packageInfo != null) {
            check(enabledSkill(skillId).canonicalSkillRecord?.get("instructions_ref") == JsonPrimitive(reference)) {
                "Skill changed during activation"
            }
            activatedPackageRefs.add(requireNotNull(reference))
        }
        return AndroidAgentHostCallResult(
            callId = request.callId,
            output = payload,
            isError = false,
        )
    }

    private suspend fun readScopedFile(
        request: AndroidAgentHostCallRequest,
        toolPlan: AgentCoreAndroidToolPlan,
    ): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val uri = request.scopedUri(toolPlan)
            val stream = context.contentResolver.openInputStream(uri)
                ?: error("Unable to open the granted document")
            val bytes = stream.use { readLimited(it, MAX_FILE_BYTES) }
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject {
                    put("uri", uri.toString())
                    put("content", bytes.decodeToString())
                    put("bytes", bytes.size)
                },
                isError = false,
                artifacts = androidAgentFileArtifacts(uri.toString(), "read")
            )
        }

    private suspend fun writeScopedFile(
        request: AndroidAgentHostCallRequest,
        toolPlan: AgentCoreAndroidToolPlan,
    ): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val uri = request.scopedUri(toolPlan)
            val content = request.arguments.text("content")
                ?: request.arguments.text("text")
                ?: error("A write host call requires content")
            val bytes = content.encodeToByteArray()
            require(bytes.size <= MAX_FILE_BYTES) { "Write exceeds the mobile file limit" }
            val stream = context.contentResolver.openOutputStream(uri, "wt")
                ?: error("Unable to open the granted document for writing")
            stream.use { it.write(bytes) }
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject {
                    put("uri", uri.toString())
                    put("bytes_written", bytes.size)
                },
                isError = false,
                artifacts = androidAgentFileArtifacts(uri.toString(), "create")
            )
        }

    private suspend fun fetchNetworkResource(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val raw = request.arguments.text("url") ?: error("A network host call requires url")
            val url = URL(raw)
            require(url.protocol == "http" || url.protocol == "https") {
                "Only HTTP(S) URLs are allowed"
            }
            val connection = (url.openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 10_000
                readTimeout = 15_000
                instanceFollowRedirects = false
                setRequestProperty("Accept", "application/json, text/plain, text/html;q=0.8, */*;q=0.1")
            }
            try {
                val status = connection.responseCode
                val source = if (status in 200..299) connection.inputStream else connection.errorStream
                val bytes = source?.use { readLimited(it, MAX_NETWORK_BYTES) } ?: ByteArray(0)
                AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = buildJsonObject {
                        put("url", url.toString())
                        put("status", status)
                        put("content_type", connection.contentType.orEmpty())
                        put("body", bytes.decodeToString())
                    },
                    isError = status !in 200..299
                )
            } finally {
                connection.disconnect()
            }
        }

    private suspend fun accessClipboard(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.Main.immediate) {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val writeText = request.arguments.text("content") ?: request.arguments.text("text")
            if (writeText != null) {
                clipboard.setPrimaryClip(ClipData.newPlainText("Nola", writeText))
                AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = buildJsonObject { put("written", true) },
                    isError = false
                )
            } else {
                val text = clipboard.primaryClip
                    ?.takeIf { it.itemCount > 0 }
                    ?.getItemAt(0)
                    ?.coerceToText(context)
                    ?.toString()
                    .orEmpty()
                AndroidAgentHostCallResult(
                    callId = request.callId,
                    output = buildJsonObject { put("content", text) },
                    isError = false
                )
            }
        }

    private suspend fun currentLocation(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val coarse = ContextCompat.checkSelfPermission(context, android.Manifest.permission.ACCESS_COARSE_LOCATION)
            require(coarse == PackageManager.PERMISSION_GRANTED) {
                "Location permission is not granted"
            }
            val manager = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
            val location: Location = manager.getProviders(true)
                .mapNotNull { provider -> runCatching { manager.getLastKnownLocation(provider) }.getOrNull() }
                .maxByOrNull { it.time }
                ?: error("No recent device location is available")
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject {
                    put("latitude", location.latitude)
                    put("longitude", location.longitude)
                    put("horizontal_accuracy_m", location.accuracy.toDouble())
                    put("timestamp_iso", Instant.ofEpochMilli(location.time).toString())
                },
                isError = false
            )
        }

    private suspend fun accessCalendar(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            if (request.toolName == "device_create_calendar_event") {
                createCalendarEvent(request)
            } else {
                listCalendarEvents(request)
            }
        }

    private fun listCalendarEvents(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult {
        val start = request.arguments.calendarInstant("start_iso", "start_ms") ?: Instant.now()
        val end = request.arguments.calendarInstant("end_iso", "end_ms") ?: start.plusSeconds(86_400)
        require(end.isAfter(start) && end.epochSecond - start.epochSecond <= 31L * 86_400L) {
            "The calendar time range must be positive and no longer than 31 days"
        }
        val uri = CalendarContract.Instances.CONTENT_URI.buildUpon().also {
            ContentUris.appendId(it, start.toEpochMilli())
            ContentUris.appendId(it, end.toEpochMilli())
        }.build()
        val projection = arrayOf(
            CalendarContract.Instances.EVENT_ID,
            CalendarContract.Instances.TITLE,
            CalendarContract.Instances.BEGIN,
            CalendarContract.Instances.END,
            CalendarContract.Instances.ALL_DAY,
            CalendarContract.Instances.CALENDAR_DISPLAY_NAME
        )
        val events = mutableListOf<JsonElement>()
        context.contentResolver.query(uri, projection, null, null, CalendarContract.Instances.BEGIN + " ASC")?.use { cursor ->
            while (cursor.moveToNext() && events.size < 200) {
                events += buildJsonObject {
                    put("id", cursor.getLong(0).toString())
                    put("title", cursor.getString(1).orEmpty())
                    put("start_iso", Instant.ofEpochMilli(cursor.getLong(2)).toString())
                    put("end_iso", Instant.ofEpochMilli(cursor.getLong(3)).toString())
                    put("all_day", cursor.getInt(4) != 0)
                    put("calendar", cursor.getString(5).orEmpty())
                }
            }
        }
        return AndroidAgentHostCallResult(
            callId = request.callId,
            output = buildJsonObject {
                put("events", kotlinx.serialization.json.JsonArray(events))
                put("truncated", events.size == 200)
            },
            isError = false
        )
    }

    private fun createCalendarEvent(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult {
        val title = request.arguments.text("title")?.trim().orEmpty()
        require(title.isNotEmpty()) { "A calendar event requires title" }
        val start = request.arguments.calendarInstant("start_iso", "start_ms")
            ?: error("A calendar event requires start_ms or start_iso")
        val end = request.arguments.calendarInstant("end_iso", "end_ms")
            ?: error("A calendar event requires end_ms or end_iso")
        require(end.isAfter(start) && end.epochSecond - start.epochSecond <= 31L * 86_400L) {
            "The calendar event must have a positive duration of at most 31 days"
        }
        val calendarId = writableCalendarId() ?: error("No writable device calendar is available")
        val values = ContentValues().apply {
            put(CalendarContract.Events.CALENDAR_ID, calendarId)
            put(CalendarContract.Events.TITLE, title)
            put(CalendarContract.Events.DTSTART, start.toEpochMilli())
            put(CalendarContract.Events.DTEND, end.toEpochMilli())
            put(CalendarContract.Events.EVENT_TIMEZONE, ZoneId.systemDefault().id)
            request.arguments.text("notes")?.let { put(CalendarContract.Events.DESCRIPTION, it) }
        }
        val uri = context.contentResolver.insert(CalendarContract.Events.CONTENT_URI, values)
            ?: error("The calendar provider rejected the new event")
        return AndroidAgentHostCallResult(
            callId = request.callId,
            output = buildJsonObject {
                put("created", true)
                put("id", ContentUris.parseId(uri).toString())
            },
            isError = false
        )
    }

    private fun writableCalendarId(): Long? {
        val projection = arrayOf(CalendarContract.Calendars._ID)
        val selection = "${CalendarContract.Calendars.CALENDAR_ACCESS_LEVEL} >= ? AND " +
            "${CalendarContract.Calendars.DELETED} = 0 AND ${CalendarContract.Calendars.VISIBLE} = 1"
        val args = arrayOf(CalendarContract.Calendars.CAL_ACCESS_CONTRIBUTOR.toString())
        return context.contentResolver.query(
            CalendarContract.Calendars.CONTENT_URI,
            projection,
            selection,
            args,
            CalendarContract.Calendars.IS_PRIMARY + " DESC"
        )?.use { cursor -> if (cursor.moveToFirst()) cursor.getLong(0) else null }
    }

    private fun AndroidAgentHostCallRequest.scopedUri(toolPlan: AgentCoreAndroidToolPlan): Uri {
        val explicit = grant?.text("uri")
        val resolved = if (explicit != null) {
            explicit
        } else {
            val nowMs = System.currentTimeMillis()
            val valid = toolPlan.scopedGrants.filter {
                it.capability == capability && it.route == "device" && it.expiresAtMs > nowMs && it.scope.isNotBlank()
            }
            val requested = arguments.text("path") ?: arguments.text("uri")
            valid.firstOrNull { it.scope == requested }?.scope
                ?: if (requested == null || !requested.startsWith("content://")) {
                    valid.singleOrNull()?.scope
                } else {
                    null
                }
        }
        val raw = resolved ?: error("The host call has no scoped URI grant")
        val uri = Uri.parse(raw)
        require(uri.scheme == "content") { "Only Android content URI grants are accepted" }
        return uri
    }

    private fun JsonObject.text(key: String): String? =
        this[key]?.jsonPrimitive?.contentOrNull

    private fun JsonObject.longValue(key: String): Long? =
        this[key]?.jsonPrimitive?.contentOrNull?.toLongOrNull()

    private fun JsonObject.instant(key: String): Instant? =
        text(key)?.let { raw -> runCatching { Instant.parse(raw) }.getOrElse { error("$key must be ISO 8601") } }

    private fun JsonObject.calendarInstant(isoKey: String, msKey: String): Instant? =
        instant(isoKey) ?: longValue(msKey)?.let(Instant::ofEpochMilli)


    private suspend fun webSearch(request: AndroidAgentHostCallRequest): JsonElement =
        withContext(Dispatchers.IO) {
            val query = request.arguments.text("query")?.trim()?.takeIf(String::isNotEmpty)
                ?: error("web_search requires query")
            val maxResults = (request.arguments.longValue("max_results")?.toInt() ?: 6).coerceIn(1, 10)
            val encoded = URLEncoder.encode(query, Charsets.UTF_8.name())
            var provider = "duckduckgo_html"
            val hits = try {
                val (status, _, bytes) = fetchPublicUrlBytes(
                    "https://html.duckduckgo.com/html/?q=$encoded", "text/html", 12_000,
                )
                check(status == 200) { "DuckDuckGo HTTP $status" }
                val html = bytes.decodeToString()
                AndroidMobileWebGuard.parseDuckDuckGoHtml(html, maxResults).also {
                    check(it.isNotEmpty() || html.contains("class=\"no-results", ignoreCase = true)) {
                        "DuckDuckGo returned an unrecognized result page"
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (first: Exception) {
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                provider = "bing_rss"
                try {
                    val (status, _, bytes) = fetchPublicUrlBytes(
                        "https://www.bing.com/search?format=rss&q=$encoded", "application/rss+xml, application/xml, text/xml", 12_000,
                    )
                    check(status == 200) { "Bing HTTP $status" }
                    val xml = bytes.decodeToString()
                    check(xml.contains("<rss", true) && xml.contains("</channel>", true)) {
                        "Bing returned an unrecognized result page"
                    }
                    AndroidMobileWebGuard.parseBingRss(xml, maxResults).also {
                        check(it.isNotEmpty() || !xml.contains("<item", true)) { "Bing results could not be read" }
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (last: Exception) {
                    error("Web search unavailable. DuckDuckGo: ${first.message}. Bing: ${last.message}")
                }
            }

            buildJsonObject {
                put("query", query)
                put("provider", provider)
                put("count", hits.size)
                put(
                    "results",
                    buildJsonArray {
                        hits.forEach { hit ->
                            add(
                                buildJsonObject {
                                    put("title", hit.title)
                                    put("url", hit.url)
                                    put("snippet", hit.snippet)
                                },
                            )
                        }
                    },
                )
            }
        }

    private suspend fun webFetch(request: AndroidAgentHostCallRequest): JsonElement =
        withContext(Dispatchers.IO) {
            val rawUrl = request.arguments.text("url")?.trim()?.takeIf(String::isNotEmpty)
                ?: error("web_fetch requires url")
            val maxChars = (request.arguments.longValue("max_chars")?.toInt() ?: 12_000).coerceIn(500, 40_000)
            val (status, contentType, bytes, finalUrl) = fetchPublicUrlBytes(
                rawUrl = rawUrl,
                accept = "text/html, application/json, text/plain;q=0.9, */*;q=0.1",
                timeoutMs = 15_000,
            )
            val rawBody = bytes.decodeToString()
            val headLower = rawBody.take(512).lowercase()
            val isHtml = contentType.lowercase().contains("html") ||
                headLower.contains("<html") ||
                headLower.contains("<!doctype html")
            val title: String
            val body: String
            val truncated: Boolean
            if (isHtml) {
                val extracted = AndroidMobileWebGuard.extractReadableText(rawBody, maxChars)
                title = extracted.title
                body = extracted.text
                truncated = extracted.truncated
            } else {
                title = ""
                if (rawBody.length > maxChars) {
                    body = rawBody.substring(0, maxChars)
                    truncated = true
                } else {
                    body = rawBody
                    truncated = false
                }
            }
            buildJsonObject {
                put("url", finalUrl)
                put("status", status)
                put("content_type", contentType)
                put("title", title)
                put("body", body)
                put("truncated", truncated)
            }
        }

    private data class FetchedUrlResponse(
        val status: Int,
        val contentType: String,
        val bytes: ByteArray,
        val finalUrl: String,
    )

    private fun fetchPublicUrlBytes(
        rawUrl: String,
        accept: String,
        timeoutMs: Int,
    ): FetchedUrlResponse {
        var currentUrl = AndroidMobileWebGuard.validatePublicUrl(rawUrl, resolveDns = true)
        repeat(4) { hop ->
            val connection = (currentUrl.openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = timeoutMs
                readTimeout = timeoutMs
                requestMethod = "GET"
                setRequestProperty(
                    "User-Agent",
                    "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
                )
                setRequestProperty("Accept", accept)
            }
            try {
                val status = connection.responseCode
                if (status in setOf(301, 302, 303, 307, 308)) {
                    require(hop < 3) { "Too many HTTP redirects" }
                    val location = connection.getHeaderField("Location")?.trim()
                        ?.takeIf(String::isNotEmpty)
                        ?: error("Redirect missing Location header")
                    val nextUrl = URL(currentUrl, location).toExternalForm()
                    currentUrl = AndroidMobileWebGuard.validatePublicUrl(nextUrl, resolveDns = true)
                    return@repeat
                }
                val stream = if (status in 200..399) connection.inputStream else connection.errorStream
                val bytes = stream?.use { readLimited(it, MAX_NETWORK_BYTES) } ?: ByteArray(0)
                return FetchedUrlResponse(
                    status = status,
                    contentType = connection.contentType ?: "",
                    bytes = bytes,
                    finalUrl = currentUrl.toExternalForm(),
                )
            } finally {
                connection.disconnect()
            }
        }
        error("Too many HTTP redirects")
    }

    private fun readLimited(input: java.io.InputStream, limit: Int): ByteArray {
        val output = ByteArrayOutputStream(minOf(limit, 32 * 1024))
        val buffer = ByteArray(16 * 1024)
        var total = 0
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            total += count
            require(total <= limit) { "Host output exceeds the mobile size limit" }
            output.write(buffer, 0, count)
        }
        return output.toByteArray()
    }
}

internal fun androidAgentFileArtifacts(uri: String, operation: String): JsonArray =
    buildJsonArray {
        val name = uri.substringBefore('?').substringAfterLast('/').ifBlank { "File" }
        add(
            buildJsonObject {
                put("uri", uri)
                put("name", name)
                put("operation", operation)
            }
        )
    }

/** SSRF-safe public URL validation, search-result parsing, and HTML text extraction for Android web tools. */
internal object AndroidMobileWebGuard {
    data class SearchHit(val title: String, val url: String, val snippet: String)
    data class ExtractedPage(val title: String, val text: String, val truncated: Boolean)

    private val scriptStyleRegex = Regex(
        "<(script|style|noscript|svg)\\b[^>]*>.*?</\\1>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val titleRegex = Regex(
        "<title\\b[^>]*>(.*?)</title>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val htmlTagRegex = Regex("<[^>]+>", RegexOption.DOT_MATCHES_ALL)
    private val whitespaceRegex = Regex("[ \\t\\r\\u000C\\u000B]+")
    private val multiNewlineRegex = Regex("\\n{3,}")
    private val ddgAnchorRegex = Regex(
        """<a\b(?=[^>]*\bclass=["'][^"']*\bresult__a\b[^"']*["'])(?=[^>]*\bhref=["']([^"']+)["'])[^>]*>(.*?)</a>""",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val ddgSnippetRegex = Regex(
        "class=\"[^\"]*result__snippet[^\"]*\"[^>]*>(.*?)</(?:a|div|span)>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val rssItemRegex = Regex(
        "<item\\b[^>]*>(.*?)</item>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val rssLinkRegex = Regex(
        "<link\\b[^>]*>(.*?)</link>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )
    private val rssDescRegex = Regex(
        "<description\\b[^>]*>(.*?)</description>",
        setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
    )

    fun validatePublicUrl(raw: String, resolveDns: Boolean = false): URL {
        val trimmed = raw.trim()
        val url = runCatching { URL(trimmed) }.getOrElse {
            throw IllegalArgumentException("A valid public HTTP(S) URL is required")
        }
        val scheme = url.protocol.lowercase()
        require(scheme == "http" || scheme == "https") { "Only http and https URLs are allowed" }
        val host = url.host.trim().lowercase().trim('[', ']')
        require(host.isNotEmpty()) { "A valid public HTTP(S) URL is required" }
        require(!isBlockedHostName(host) && !isPrivateIpLiteral(host)) {
            "Access to private or local host '$host' is blocked"
        }
        if (resolveDns) {
            val addresses = InetAddress.getAllByName(host)
            require(addresses.isNotEmpty()) { "Unable to resolve host '$host'" }
            for (addr in addresses) {
                require(!isPrivateAddress(addr)) {
                    "Access to private or local address for host '$host' is blocked"
                }
            }
        }
        return url
    }

    private fun isBlockedHostName(host: String): Boolean =
        host == "localhost" ||
            host == "localhost.localdomain" ||
            host.endsWith(".localhost") ||
            host.endsWith(".local") ||
            host.endsWith(".internal") ||
            host.endsWith(".home.arpa") ||
            host == "metadata.google.internal"

    private fun isPrivateIpLiteral(host: String): Boolean {
        val ipv4Parts = host.split('.')
        if (ipv4Parts.size == 4 && ipv4Parts.all { it.toIntOrNull() in 0..255 }) {
            val a = ipv4Parts[0].toInt()
            val b = ipv4Parts[1].toInt()
            return isPrivateIpv4Octets(a, b)
        }
        if (host.contains(':')) {
            return runCatching {
                val addr = InetAddress.getByName(host)
                isPrivateAddress(addr)
            }.getOrDefault(true)
        }
        return false
    }

    private fun isPrivateAddress(addr: InetAddress): Boolean {
        if (addr.isAnyLocalAddress || addr.isLoopbackAddress || addr.isLinkLocalAddress ||
            addr.isSiteLocalAddress || addr.isMulticastAddress) {
            return true
        }
        val bytes = addr.address
        if (bytes.size == 4) {
            val a = bytes[0].toInt() and 0xff
            val b = bytes[1].toInt() and 0xff
            return isPrivateIpv4Octets(a, b)
        }
        if (bytes.size == 16) {
            val b0 = bytes[0].toInt() and 0xff
            val b1 = bytes[1].toInt() and 0xff
            if ((b0 and 0xfe) == 0xfc) return true // fc00::/7 ULA
            if (b0 == 0xfe && (b1 and 0xc0) == 0x80) return true // fe80::/10 link-local
            val isV4Mapped = (0 until 10).all { bytes[it].toInt() == 0 } &&
                (bytes[10].toInt() and 0xff) == 0xff &&
                (bytes[11].toInt() and 0xff) == 0xff
            if (isV4Mapped) {
                return isPrivateIpv4Octets(bytes[12].toInt() and 0xff, bytes[13].toInt() and 0xff)
            }
        }
        return false
    }

    private fun isPrivateIpv4Octets(a: Int, b: Int): Boolean =
        a == 0 ||
            a == 10 ||
            a == 127 ||
            (a == 100 && b in 64..127) ||
            (a == 169 && b == 254) ||
            (a == 172 && b in 16..31) ||
            (a == 192 && b == 168) ||
            a >= 224

    fun extractReadableText(html: String, maxChars: Int): ExtractedPage {
        val title = titleRegex.find(html)?.groupValues?.getOrNull(1)
            ?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }
            .orEmpty()
        val noHeadMeta = titleRegex.replace(scriptStyleRegex.replace(html, "\n"), "\n")
        val stripped = htmlTagRegex.replace(noHeadMeta, " ")
        val normalized = normalizeWhitespace(decodeEntities(stripped))
        return if (normalized.length > maxChars) {
            ExtractedPage(title = title, text = normalized.substring(0, maxChars), truncated = true)
        } else {
            ExtractedPage(title = title, text = normalized, truncated = false)
        }
    }

    fun parseDuckDuckGoHtml(html: String, limit: Int): List<SearchHit> {
        val anchors = ddgAnchorRegex.findAll(html).toList()
        val snippets = ddgSnippetRegex.findAll(html).toList()
        val out = ArrayList<SearchHit>(minOf(limit, anchors.size))
        for ((index, match) in anchors.withIndex()) {
            if (out.size >= limit) break
            val rawHref = decodeEntities(match.groupValues[1])
            val resolvedUrl = unwrapDuckDuckGoUrl(rawHref)
            if (runCatching { validatePublicUrl(resolvedUrl, resolveDns = false) }.isFailure) continue
            val title = normalizeWhitespace(decodeEntities(htmlTagRegex.replace(match.groupValues[2], " ")))
            if (title.isEmpty()) continue
            val snippet = snippets.getOrNull(index)?.groupValues?.getOrNull(1)
                ?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }
                .orEmpty()
            out.add(SearchHit(title = title, url = resolvedUrl, snippet = snippet))
        }
        return out
    }

    fun parseBingRss(xml: String, limit: Int): List<SearchHit> {
        val out = ArrayList<SearchHit>(limit)
        for (match in rssItemRegex.findAll(xml)) {
            if (out.size >= limit) break
            val block = match.groupValues[1]
            val title = titleRegex.find(block)?.groupValues?.getOrNull(1)
                ?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }
                .orEmpty()
            val link = rssLinkRegex.find(block)?.groupValues?.getOrNull(1)
                ?.let { decodeEntities(it).trim() }
                .orEmpty()
            val snippet = rssDescRegex.find(block)?.groupValues?.getOrNull(1)
                ?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }
                .orEmpty()
            if (title.isEmpty()) continue
            if (runCatching { validatePublicUrl(link, resolveDns = false) }.isFailure) continue
            out.add(SearchHit(title = title, url = link, snippet = snippet))
        }
        return out
    }

    private fun unwrapDuckDuckGoUrl(raw: String): String {
        val normalized = if (raw.startsWith("//")) "https:$raw" else raw
        val query = normalized.substringAfter('?', "")
        val uddg = query.split('&')
            .firstOrNull { it.startsWith("uddg=") }
            ?.substringAfter("uddg=")
            ?.takeIf(String::isNotEmpty)
        return if (uddg != null) {
            runCatching { URLDecoder.decode(uddg, Charsets.UTF_8.name()) }.getOrDefault(normalized)
        } else {
            normalized
        }
    }

    private fun decodeEntities(text: String): String =
        text.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&apos;", "'")
            .replace("&nbsp;", " ")
            .replace("<![CDATA[", "")
            .replace("]]>", "")

    private fun normalizeWhitespace(text: String): String {
        val compact = whitespaceRegex.replace(text, " ")
        val lines = compact.split('\n').joinToString("\n") { it.trim() }
        return multiNewlineRegex.replace(lines, "\n\n").trim()
    }
}
