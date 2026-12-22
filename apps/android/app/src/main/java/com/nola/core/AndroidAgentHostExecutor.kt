@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import android.content.*
import android.content.pm.PackageManager
import android.location.*
import android.net.Uri
import android.provider.CalendarContract
import androidx.core.content.ContextCompat
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.domain.model.UploadedContent
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.io.*
import java.net.*
import java.time.*

data class AndroidAgentHostCallRequest(
    val callId: String,
    val toolName: String,
    val capability: String,
    val arguments: JsonObject,
    val grant: JsonObject?,
)

data class AndroidAgentHostCallResult(
    val callId: String,
    val output: JsonElement,
    val isError: Boolean,
    val artifacts: JsonArray = JsonArray(emptyList()),
)

class AndroidAgentHostExecutor(
    private val context: Context,
    private val memoryProfileDataStore: MemoryProfileDataStore,
) {
    fun runtimeHandlerCapabilities(): Set<String> = AndroidAgentToolRegistry.capabilities
    fun runtimeHandlerIds(): Set<String> = AndroidAgentToolRegistry.handlerIds

    private fun requireAllowedByPlan(request: AndroidAgentHostCallRequest, plan: AgentCoreAndroidToolPlan) {
        require(plan.receiptIsValid()) { "The Core tool plan is expired or invalid" }
        require(plan.allows(request.toolName, request.capability, route = "device")) {
            "Tool execution is not present in the bound Core tool plan"
        }
    }

    companion object {
        private const val MAX_FILE_BYTES = 1_000_000
        private const val MAX_NETWORK_BYTES = 2_000_000
        private const val MAX_SKILL_BYTES = 256_000
        private val GITHUB_SKILL_TOOLS = setOf("device_github_skill_find", "device_github_skill_install", "device_skill_read_resource")
        private val REDIRECT_STATUSES = setOf(301, 302, 303, 307, 308)
    }

    suspend fun execute(
        request: AndroidAgentHostCallRequest,
        toolPlan: AgentCoreAndroidToolPlan,
        activatedPackageRefs: MutableSet<String> = mutableSetOf(),
    ): AndroidAgentHostCallResult = runCatching {
        requireAllowedByPlan(request, toolPlan)
        require(!request.toolName.startsWith("host.") && !request.toolName.startsWith("host_")) {
            "Host tools cannot execute in the Android device executor"
        }
        when {
            request.toolName == "web_search" -> AndroidAgentHostCallResult(request.callId, webSearch(request), false)
            request.toolName == "web_fetch" -> AndroidAgentHostCallResult(request.callId, webFetch(request), false)
            request.toolName in GITHUB_SKILL_TOOLS -> githubSkill(request, activatedPackageRefs)
            request.toolName == "skill_invoke" -> invokeSkill(request, activatedPackageRefs)
            request.toolName == "memory_search" -> AndroidAgentHostCallResult(request.callId, searchMemory(request), false)
            request.capability == "files_read" -> readScopedFile(request, toolPlan)
            request.capability == "files_write" -> writeScopedFile(request, toolPlan)
            request.capability == "clipboard" -> accessClipboard(request)
            request.capability == "location" -> currentLocation(request)
            request.capability == "calendar" -> accessCalendar(request)
            else -> error("Capability ${request.capability} has no Android host executor")
        }
    }.getOrElse { error ->
        if (error is CancellationException) throw error
        AndroidAgentHostCallResult(
            callId = request.callId,
            output = buildJsonObject {
                put("error", error.message ?: "Android host call failed")
                put("capability", request.capability)
                put("tool_name", request.toolName)
            },
            isError = true,
        )
    }

    private suspend fun searchMemory(request: AndroidAgentHostCallRequest): JsonElement {
        require(request.arguments.keys.all { it == "query" || it == "limit" }) {
            "Personal memory search accepts only query and limit. Local conversation/workspace scopes are unavailable in this tool."
        }
        val query = request.arguments.text("query")?.trim()?.takeIf(String::isNotEmpty) ?: error("memory_search requires query")
        val limit = request.arguments.text("limit")?.toIntOrNull()?.coerceIn(1, 20) ?: 8
        val plan = checkNotNull(AgentCoreMemorySelection.selectProfile(memoryProfileDataStore.recallProfileMemories(query, 50), AgentCoreMemoryRecallMode.ON_DEMAND, limit))
        return buildJsonObject {
            put("type", "memory_search_result")
            put("query", query)
            put("matches", buildJsonArray {
                plan.selected.forEach { s ->
                    add(buildJsonObject {
                        put("memory_id", s.record.id)
                        put("content", s.record.content)
                        put("kind", s.record.kind.name.lowercase())
                        put("source", s.record.provenance.source)
                        put("requires_current_state_verification", s.requiresCurrentStateVerification)
                    })
                }
            })
            put("plan_digest", plan.planDigest)
        }
    }

    private suspend fun enabledSkill(id: String): UploadedContent {
        val principal = memoryProfileDataStore.getOrCreateResourcePrincipalId()
        val skills = memoryProfileDataStore.skills().filter { it.enabled && it.content.isNotBlank() && AndroidManagedResourceAccess.canReadContent(it, principal) }
        return skills.singleOrNull { it.resourceId == id } ?: skills.singleOrNull { it.name.trim() == id }
            ?: error("Unknown, disabled, or ambiguous Skill: $id")
    }

    private suspend fun githubSkill(request: AndroidAgentHostCallRequest, activatedPackageRefs: Set<String>): AndroidAgentHostCallResult {
        fun arg(key: String) = requireNotNull(request.arguments.text(key)?.takeIf { it.isNotBlank() }) { "Missing $key" }
        val result = when (request.toolName) {
            "device_github_skill_find" -> memoryProfileDataStore.githubSkillPackage("find", "query" to arg("query"))
            "device_github_skill_install" -> {
                val prepared = memoryProfileDataStore.githubSkillPackage("prepare", "url" to arg("url"))
                if (prepared["status"]?.jsonPrimitive?.content == "prepared") {
                    memoryProfileDataStore.registerGithubSkill(prepared)
                    buildJsonObject {
                        put("status", "installed"); put("id", prepared.getValue("id"))
                        put("enabled", true); put("source_url", prepared.getValue("source_url"))
                    }
                } else prepared
            }
            else -> {
                val skill = enabledSkill(arg("skill"))
                val ref = requireNotNull(skill.canonicalSkillRecord?.get("instructions_ref")?.jsonPrimitive?.content)
                require(ref.startsWith("nola://github-skills/")) { "This Skill has no installed GitHub package" }
                require(ref in activatedPackageRefs) { "Invoke this Skill before reading its files" }
                val res = memoryProfileDataStore.githubSkillPackage("read", "instructions_ref" to ref, "path" to arg("path"))
                require(enabledSkill(arg("skill")).canonicalSkillRecord?.get("instructions_ref") == JsonPrimitive(ref)) {
                    "Skill changed while reading the package"
                }
                res
            }
        }
        return AndroidAgentHostCallResult(request.callId, result, false)
    }

    private suspend fun invokeSkill(request: AndroidAgentHostCallRequest, activatedPackageRefs: MutableSet<String>): AndroidAgentHostCallResult {
        val skillId = request.arguments.text("skill")?.trim().orEmpty()
        require(skillId.isNotEmpty()) { "A Skill invocation requires an exact advertised name" }
        val matched = enabledSkill(skillId)
        val reference = matched.canonicalSkillRecord?.get("instructions_ref")?.jsonPrimitive?.contentOrNull
        val packageInfo = reference?.takeIf { it.startsWith("nola://github-skills/") }?.let {
            memoryProfileDataStore.githubSkillPackage("resolve", "instructions_ref" to it)
        }
        val instructions = matched.content
        require(instructions.encodeToByteArray().size <= MAX_SKILL_BYTES) { "Skill instructions exceed the Android size limit" }
        val version = matched.version?.trim()?.takeIf(String::isNotEmpty) ?: "local"
        val canonicalId = matched.resourceId?.trim()?.takeIf(String::isNotEmpty) ?: skillId
        val encodedId = Uri.encode(canonicalId)
        val encodedVersion = Uri.encode(version)
        val activation = request.arguments.text("activation")?.trim()?.takeIf { it == "session" } ?: "turn"
        val payload = buildJsonObject {
            put("type", "invoked_skill"); put("skill_id", canonicalId); put("name", matched.name)
            put("display_name", matched.name); put("summary", matched.description); put("version", version)
            put("instructions_ref", if (packageInfo == null) "skill://$encodedId/$encodedVersion/SKILL.md" else reference)
            put("base_directory", packageInfo?.get("base_directory") ?: JsonPrimitive("android://skills/$encodedId"))
            if (packageInfo != null) put("_nola_execution_context", buildJsonObject {
                put("resource_reader", "device_skill_read_resource"); put("skill", canonicalId)
                put("path_base", "Pass paths relative to this Skill directory, including shared files referenced by its manifest.")
            })
            put("mode", "inline")
            put("budget", buildJsonObject { put("max_model_turns", 8); put("max_tool_calls", 32); put("max_elapsed_millis", 300_000) })
            put("arguments", request.arguments["args"] ?: JsonObject(emptyMap()))
            put("instructions", instructions)
            put("required_tools", JsonArray(matched.requiredTools.map { buildJsonObject { put("provider", "builtin"); put("tool_name", it) } }))
            put("validation_steps", JsonArray(matched.validationSteps.map(::JsonPrimitive)))
            put("activation", activation)
        }
        if (packageInfo != null) {
            check(enabledSkill(skillId).canonicalSkillRecord?.get("instructions_ref") == JsonPrimitive(reference)) { "Skill changed during activation" }
            activatedPackageRefs.add(requireNotNull(reference))
        }
        return AndroidAgentHostCallResult(request.callId, payload, false)
    }

    private suspend fun readScopedFile(request: AndroidAgentHostCallRequest, toolPlan: AgentCoreAndroidToolPlan): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val uri = request.scopedUri(toolPlan)
            val bytes = (context.contentResolver.openInputStream(uri) ?: error("Unable to open the granted document")).use { readLimited(it, MAX_FILE_BYTES) }
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject { put("uri", uri.toString()); put("content", bytes.decodeToString()); put("bytes", bytes.size) },
                isError = false, artifacts = androidAgentFileArtifacts(uri.toString(), "read"),
            )
        }

    private suspend fun writeScopedFile(request: AndroidAgentHostCallRequest, toolPlan: AgentCoreAndroidToolPlan): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            val uri = request.scopedUri(toolPlan)
            val content = request.arguments.text("content") ?: request.arguments.text("text") ?: error("A write host call requires content")
            val bytes = content.encodeToByteArray()
            require(bytes.size <= MAX_FILE_BYTES) { "Write exceeds the mobile file limit" }
            (context.contentResolver.openOutputStream(uri, "wt") ?: error("Unable to open the granted document for writing")).use { it.write(bytes) }
            AndroidAgentHostCallResult(
                callId = request.callId,
                output = buildJsonObject { put("uri", uri.toString()); put("bytes_written", bytes.size) },
                isError = false, artifacts = androidAgentFileArtifacts(uri.toString(), "create"),
            )
        }

    private suspend fun accessClipboard(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.Main.immediate) {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val writeText = request.arguments.text("content") ?: request.arguments.text("text")
            if (writeText != null) {
                clipboard.setPrimaryClip(ClipData.newPlainText("Nola", writeText))
                AndroidAgentHostCallResult(request.callId, buildJsonObject { put("written", true) }, false)
            } else {
                val text = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                AndroidAgentHostCallResult(request.callId, buildJsonObject { put("content", text) }, false)
            }
        }

    private suspend fun currentLocation(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            require(ContextCompat.checkSelfPermission(context, android.Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED) {
                "Location permission is not granted"
            }
            val manager = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
            val location: Location = manager.getProviders(true)
                .mapNotNull { runCatching { manager.getLastKnownLocation(it) }.getOrNull() }
                .maxByOrNull { it.time } ?: error("No recent device location is available")
            AndroidAgentHostCallResult(request.callId, buildJsonObject {
                put("latitude", location.latitude); put("longitude", location.longitude)
                put("horizontal_accuracy_m", location.accuracy.toDouble())
                put("timestamp_iso", Instant.ofEpochMilli(location.time).toString())
            }, false)
        }

    private suspend fun accessCalendar(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult =
        withContext(Dispatchers.IO) {
            if (request.toolName == "device_create_calendar_event") createCalendarEvent(request) else listCalendarEvents(request)
        }

    private fun listCalendarEvents(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult {
        val start = request.arguments.calendarInstant("start_iso", "start_ms") ?: Instant.now()
        val end = request.arguments.calendarInstant("end_iso", "end_ms") ?: start.plusSeconds(86_400)
        require(end.isAfter(start) && end.epochSecond - start.epochSecond <= 31L * 86_400L) {
            "The calendar time range must be positive and no longer than 31 days"
        }
        val uri = CalendarContract.Instances.CONTENT_URI.buildUpon().also {
            ContentUris.appendId(it, start.toEpochMilli()); ContentUris.appendId(it, end.toEpochMilli())
        }.build()
        val projection = arrayOf(
            CalendarContract.Instances.EVENT_ID, CalendarContract.Instances.TITLE, CalendarContract.Instances.BEGIN,
            CalendarContract.Instances.END, CalendarContract.Instances.ALL_DAY, CalendarContract.Instances.CALENDAR_DISPLAY_NAME,
        )
        val events = mutableListOf<JsonElement>()
        context.contentResolver.query(uri, projection, null, null, "${CalendarContract.Instances.BEGIN} ASC")?.use { c ->
            while (c.moveToNext() && events.size < 200) events += buildJsonObject {
                put("id", c.getLong(0).toString()); put("title", c.getString(1).orEmpty())
                put("start_iso", Instant.ofEpochMilli(c.getLong(2)).toString())
                put("end_iso", Instant.ofEpochMilli(c.getLong(3)).toString())
                put("all_day", c.getInt(4) != 0); put("calendar", c.getString(5).orEmpty())
            }
        }
        return AndroidAgentHostCallResult(request.callId, buildJsonObject { put("events", JsonArray(events)); put("truncated", events.size == 200) }, false)
    }

    private fun createCalendarEvent(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult {
        val title = request.arguments.text("title")?.trim().orEmpty()
        require(title.isNotEmpty()) { "A calendar event requires title" }
        val start = request.arguments.calendarInstant("start_iso", "start_ms") ?: error("A calendar event requires start_ms or start_iso")
        val end = request.arguments.calendarInstant("end_iso", "end_ms") ?: error("A calendar event requires end_ms or end_iso")
        require(end.isAfter(start) && end.epochSecond - start.epochSecond <= 31L * 86_400L) {
            "The calendar event must have a positive duration of at most 31 days"
        }
        val calendarId = writableCalendarId() ?: error("No writable device calendar is available")
        val values = ContentValues().apply {
            put(CalendarContract.Events.CALENDAR_ID, calendarId); put(CalendarContract.Events.TITLE, title)
            put(CalendarContract.Events.DTSTART, start.toEpochMilli()); put(CalendarContract.Events.DTEND, end.toEpochMilli())
            put(CalendarContract.Events.EVENT_TIMEZONE, ZoneId.systemDefault().id)
            request.arguments.text("notes")?.let { put(CalendarContract.Events.DESCRIPTION, it) }
        }
        val uri = context.contentResolver.insert(CalendarContract.Events.CONTENT_URI, values) ?: error("The calendar provider rejected the new event")
        return AndroidAgentHostCallResult(request.callId, buildJsonObject { put("created", true); put("id", ContentUris.parseId(uri).toString()) }, false)
    }

    private fun writableCalendarId(): Long? = context.contentResolver.query(
        CalendarContract.Calendars.CONTENT_URI, arrayOf(CalendarContract.Calendars._ID),
        "${CalendarContract.Calendars.CALENDAR_ACCESS_LEVEL} >= ? AND ${CalendarContract.Calendars.DELETED} = 0 AND ${CalendarContract.Calendars.VISIBLE} = 1",
        arrayOf(CalendarContract.Calendars.CAL_ACCESS_CONTRIBUTOR.toString()), "${CalendarContract.Calendars.IS_PRIMARY} DESC",
    )?.use { if (it.moveToFirst()) it.getLong(0) else null }

    private fun AndroidAgentHostCallRequest.scopedUri(toolPlan: AgentCoreAndroidToolPlan): Uri {
        val resolved = grant?.text("uri") ?: run {
            val nowMs = System.currentTimeMillis()
            val valid = toolPlan.scopedGrants.filter { it.capability == capability && it.route == "device" && it.expiresAtMs > nowMs && it.scope.isNotBlank() }
            val requested = arguments.text("path") ?: arguments.text("uri")
            valid.firstOrNull { it.scope == requested }?.scope
                ?: if (requested == null || !requested.startsWith("content://")) valid.singleOrNull()?.scope else null
        }
        val uri = Uri.parse(resolved ?: error("The host call has no scoped URI grant"))
        require(uri.scheme == "content") { "Only Android content URI grants are accepted" }
        return uri
    }

    private fun JsonObject.text(key: String): String? = this[key]?.jsonPrimitive?.contentOrNull
    private fun JsonObject.longValue(key: String): Long? = text(key)?.toLongOrNull()
    private fun JsonObject.instant(key: String): Instant? = text(key)?.let { runCatching { Instant.parse(it) }.getOrElse { error("$key must be ISO 8601") } }
    private fun JsonObject.calendarInstant(isoKey: String, msKey: String): Instant? = instant(isoKey) ?: longValue(msKey)?.let(Instant::ofEpochMilli)

    private fun tryExecuteCoreWebTool(tool: String, arguments: JsonObject): JsonElement? {
        if (!AgentCoreNative.isApplicationAvailable) return null
        val reqBytes = buildJsonObject { put("tool", tool); put("arguments", arguments) }.toString().toByteArray(Charsets.UTF_8)
        val raw = runCatching { AgentCoreNative.nativeWebToolExecute(reqBytes) }.getOrNull() ?: return null
        val obj = runCatching { NolaJson.Default.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject }.getOrNull() ?: return null
        return if (obj["ok"]?.jsonPrimitive?.content == "true") obj["payload"] else null
    }

    private suspend fun webSearch(request: AndroidAgentHostCallRequest): JsonElement = withContext(Dispatchers.IO) {
        tryExecuteCoreWebTool("web_search", request.arguments)?.let { return@withContext it }
        val query = request.arguments.text("query")?.trim()?.takeIf(String::isNotEmpty) ?: error("web_search requires query")
        val maxResults = (request.arguments.longValue("max_results")?.toInt() ?: 6).coerceIn(1, 10)
        val encoded = URLEncoder.encode(query, Charsets.UTF_8.name())
        val (status, _, bytes) = fetchPublicUrlBytes("https://html.duckduckgo.com/html/?q=$encoded", "text/html", 12_000)
        check(status == 200) { "DuckDuckGo HTTP $status" }
        val html = bytes.decodeToString()
        val hits = AndroidMobileWebGuard.parseDuckDuckGoHtml(html, maxResults).also {
            check(it.isNotEmpty() || html.contains("class=\"no-results", ignoreCase = true)) { "DuckDuckGo returned an unrecognized result page" }
        }
        buildJsonObject {
            put("query", query); put("provider", "duckduckgo_html"); put("count", hits.size)
            put("results", buildJsonArray { hits.forEach { h -> add(buildJsonObject { put("title", h.title); put("url", h.url); put("snippet", h.snippet) }) } })
        }
    }

    private suspend fun webFetch(request: AndroidAgentHostCallRequest): JsonElement = withContext(Dispatchers.IO) {
        tryExecuteCoreWebTool("web_fetch", request.arguments)?.let { return@withContext it }
        val rawUrl = request.arguments.text("url")?.trim()?.takeIf(String::isNotEmpty) ?: error("web_fetch requires url")
        val maxChars = (request.arguments.longValue("max_chars")?.toInt() ?: 12_000).coerceIn(500, 40_000)
        val (status, contentType, bytes, finalUrl) = fetchPublicUrlBytes(rawUrl, "text/html, application/json, text/plain;q=0.9, */*;q=0.1", 15_000)
        val rawBody = bytes.decodeToString()
        val headLower = rawBody.take(512).lowercase()
        val isHtml = contentType.lowercase().contains("html") || headLower.contains("<html") || headLower.contains("<!doctype html")
        val extracted = if (isHtml) AndroidMobileWebGuard.extractReadableText(rawBody, maxChars)
        else AndroidMobileWebGuard.ExtractedPage("", if (rawBody.length > maxChars) rawBody.substring(0, maxChars) else rawBody, rawBody.length > maxChars)
        buildJsonObject {
            put("url", finalUrl); put("status", status); put("content_type", contentType)
            put("title", extracted.title); put("body", extracted.text); put("truncated", extracted.truncated)
        }
    }

    private data class FetchedUrlResponse(val status: Int, val contentType: String, val bytes: ByteArray, val finalUrl: String)

    private fun fetchPublicUrlBytes(rawUrl: String, accept: String, timeoutMs: Int): FetchedUrlResponse {
        var currentUrl = AndroidMobileWebGuard.validatePublicUrl(rawUrl, resolveDns = true)
        repeat(4) { hop ->
            val conn = (currentUrl.openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false; connectTimeout = timeoutMs; readTimeout = timeoutMs; requestMethod = "GET"
                setRequestProperty("User-Agent", "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36")
                setRequestProperty("Accept", accept)
            }
            try {
                val status = conn.responseCode
                if (status in REDIRECT_STATUSES) {
                    require(hop < 3) { "Too many HTTP redirects" }
                    val location = conn.getHeaderField("Location")?.trim()?.takeIf(String::isNotEmpty) ?: error("Redirect missing Location header")
                    currentUrl = AndroidMobileWebGuard.validatePublicUrl(URL(currentUrl, location).toExternalForm(), resolveDns = true)
                    return@repeat
                }
                val stream = if (status in 200..399) conn.inputStream else conn.errorStream
                val bytes = stream?.use { readLimited(it, MAX_NETWORK_BYTES) } ?: ByteArray(0)
                return FetchedUrlResponse(status, conn.contentType ?: "", bytes, currentUrl.toExternalForm())
            } finally { conn.disconnect() }
        }
        error("Too many HTTP redirects")
    }

    private fun readLimited(input: InputStream, limit: Int): ByteArray {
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

internal fun androidAgentFileArtifacts(uri: String, operation: String): JsonArray = buildJsonArray {
    add(buildJsonObject {
        put("uri", uri)
        put("name", uri.substringBefore('?').substringAfterLast('/').ifBlank { "File" })
        put("operation", operation)
    })
}

/** SSRF-safe public URL validation, search-result parsing, and HTML text extraction for Android web tools. */
internal object AndroidMobileWebGuard {
    data class SearchHit(val title: String, val url: String, val snippet: String)
    data class ExtractedPage(val title: String, val text: String, val truncated: Boolean)

    private val scriptStyleRegex = Regex("<(script|style|noscript|svg)\\b[^>]*>.*?</\\1>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
    private val titleRegex = Regex("<title\\b[^>]*>(.*?)</title>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
    private val htmlTagRegex = Regex("<[^>]+>", RegexOption.DOT_MATCHES_ALL)
    private val whitespaceRegex = Regex("[ \\t\\r\\u000C\\u000B]+")
    private val multiNewlineRegex = Regex("\\n{3,}")
    private val ddgAnchorRegex = Regex("""<a\b(?=[^>]*\bclass=["'][^"']*\bresult__a\b[^"']*["'])(?=[^>]*\bhref=["']([^"']+)["'])[^>]*>(.*?)</a>""", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
    private val ddgSnippetRegex = Regex("class=\"[^\"]*result__snippet[^\"]*\"[^>]*>(.*?)</(?:a|div|span)>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))

    fun validatePublicUrl(raw: String, resolveDns: Boolean = false): URL {
        val url = runCatching { URL(raw.trim()) }.getOrElse { throw IllegalArgumentException("A valid public HTTP(S) URL is required") }
        require(url.protocol.lowercase() in setOf("http", "https")) { "Only http and https URLs are allowed" }
        val host = url.host.trim().lowercase().trim('[', ']')
        require(host.isNotEmpty()) { "A valid public HTTP(S) URL is required" }
        require(!isBlockedHostName(host) && !isPrivateIpLiteral(host)) { "Access to private or local host '$host' is blocked" }
        if (resolveDns) {
            val addresses = InetAddress.getAllByName(host)
            require(addresses.isNotEmpty()) { "Unable to resolve host '$host'" }
            for (addr in addresses) require(!isPrivateAddress(addr)) { "Access to private or local address for host '$host' is blocked" }
        }
        return url
    }

    private fun isBlockedHostName(host: String): Boolean =
        host == "localhost" || host == "localhost.localdomain" || host == "metadata.google.internal" ||
            host.endsWith(".localhost") || host.endsWith(".local") || host.endsWith(".internal") || host.endsWith(".home.arpa")

    private fun isPrivateIpLiteral(host: String): Boolean {
        val parts = host.split('.')
        if (parts.size == 4 && parts.all { it.toIntOrNull() in 0..255 }) return isPrivateIpv4Octets(parts[0].toInt(), parts[1].toInt())
        if (host.contains(':')) return runCatching { isPrivateAddress(InetAddress.getByName(host)) }.getOrDefault(true)
        return false
    }

    private fun isPrivateAddress(addr: InetAddress): Boolean {
        if (addr.isAnyLocalAddress || addr.isLoopbackAddress || addr.isLinkLocalAddress || addr.isSiteLocalAddress || addr.isMulticastAddress) return true
        val bytes = addr.address
        if (bytes.size == 4) return isPrivateIpv4Octets(bytes[0].toInt() and 0xff, bytes[1].toInt() and 0xff)
        if (bytes.size == 16) {
            val b0 = bytes[0].toInt() and 0xff; val b1 = bytes[1].toInt() and 0xff
            if ((b0 and 0xfe) == 0xfc || (b0 == 0xfe && (b1 and 0xc0) == 0x80)) return true
            val isV4Mapped = (0 until 10).all { bytes[it].toInt() == 0 } && (bytes[10].toInt() and 0xff) == 0xff && (bytes[11].toInt() and 0xff) == 0xff
            if (isV4Mapped) return isPrivateIpv4Octets(bytes[12].toInt() and 0xff, bytes[13].toInt() and 0xff)
        }
        return false
    }

    private fun isPrivateIpv4Octets(a: Int, b: Int): Boolean =
        a == 0 || a == 10 || a == 127 || (a == 100 && b in 64..127) || (a == 169 && b == 254) ||
            (a == 172 && b in 16..31) || (a == 192 && b == 168) || a >= 224

    fun extractReadableText(html: String, maxChars: Int): ExtractedPage {
        val title = titleRegex.find(html)?.groupValues?.getOrNull(1)?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }.orEmpty()
        val normalized = normalizeWhitespace(decodeEntities(htmlTagRegex.replace(titleRegex.replace(scriptStyleRegex.replace(html, "\n"), "\n"), " ")))
        return if (normalized.length > maxChars) ExtractedPage(title, normalized.substring(0, maxChars), true) else ExtractedPage(title, normalized, false)
    }

    fun parseDuckDuckGoHtml(html: String, limit: Int): List<SearchHit> {
        val anchors = ddgAnchorRegex.findAll(html).toList()
        val snippets = ddgSnippetRegex.findAll(html).toList()
        val out = ArrayList<SearchHit>(minOf(limit, anchors.size))
        for ((index, match) in anchors.withIndex()) {
            if (out.size >= limit) break
            val resolvedUrl = unwrapDuckDuckGoUrl(decodeEntities(match.groupValues[1]))
            if (runCatching { validatePublicUrl(resolvedUrl, resolveDns = false) }.isFailure) continue
            val title = normalizeWhitespace(decodeEntities(htmlTagRegex.replace(match.groupValues[2], " ")))
            if (title.isEmpty()) continue
            val snippet = snippets.getOrNull(index)?.groupValues?.getOrNull(1)?.let { normalizeWhitespace(decodeEntities(htmlTagRegex.replace(it, " "))) }.orEmpty()
            out.add(SearchHit(title, resolvedUrl, snippet))
        }
        return out
    }

    private fun unwrapDuckDuckGoUrl(raw: String): String {
        val normalized = if (raw.startsWith("//")) "https:$raw" else raw
        val uddg = normalized.substringAfter('?', "").split('&').firstOrNull { it.startsWith("uddg=") }?.substringAfter("uddg=")?.takeIf(String::isNotEmpty)
        return if (uddg != null) runCatching { URLDecoder.decode(uddg, Charsets.UTF_8.name()) }.getOrDefault(normalized) else normalized
    }

    private fun decodeEntities(text: String): String = text.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
        .replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&nbsp;", " ")
        .replace("<![CDATA[", "").replace("]]>", "")

    private fun normalizeWhitespace(text: String): String =
        multiNewlineRegex.replace(whitespaceRegex.replace(text, " ").split('\n').joinToString("\n") { it.trim() }, "\n\n").trim()
}
