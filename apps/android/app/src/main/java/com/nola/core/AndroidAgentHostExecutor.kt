package com.nola.core

import android.Manifest
import android.content.*
import android.content.pm.PackageManager
import android.location.*
import android.net.Uri
import android.provider.CalendarContract
import androidx.core.content.ContextCompat
import androidx.core.location.LocationManagerCompat
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.io.*
import java.net.*
import java.time.*
import kotlin.coroutines.resume

data class AndroidAgentHostCallRequest(
    val callId: String,
    val toolName: String,
    val capability: String,
    val arguments: JsonObject,
    /** The document that the person picked for this call. */
    val uri: String? = null,
)

data class AndroidAgentHostCallResult(val callId: String, val output: JsonElement, val isError: Boolean)

/** Does on this phone what a chat asked for. Core names these actions, describes them and has the person asked before each. */
class AndroidAgentHostExecutor(private val context: Context) {
    companion object {
        /** What a chat on this phone can ask of it. Its files come as attachments. */
        val capabilities = listOf("clipboard", "location", "calendar")
        private const val MAX_FILE_BYTES = 1_000_000
        private const val FRESH_LOCATION_MS = 120_000L
        private const val LOCATION_WAIT_MS = 15_000L
    }

    suspend fun execute(request: AndroidAgentHostCallRequest): AndroidAgentHostCallResult = runCatching {
        val output = when (request.capability) {
            "files_read" -> readPickedFile(request)
            "files_write" -> writePickedFile(request)
            "clipboard" -> accessClipboard(request)
            "location" -> currentLocation()
            "calendar" -> withContext(Dispatchers.IO) {
                if (request.toolName == AndroidConversationDataTools.LEGACY_CALENDAR) listCalendarEvents(request) else createCalendarEvent(request)
            }
            else -> error("This phone cannot do ${request.toolName}")
        }
        AndroidAgentHostCallResult(request.callId, output, isError = false)
    }.getOrElse { error ->
        if (error is CancellationException) throw error
        AndroidAgentHostCallResult(request.callId, buildJsonObject {
            put("error", error.message ?: "Android host call failed")
            put("capability", request.capability)
            put("tool_name", request.toolName)
        }, isError = true)
    }

    private suspend fun readPickedFile(request: AndroidAgentHostCallRequest): JsonObject = withContext(Dispatchers.IO) {
        val uri = request.picked()
        val bytes = (context.contentResolver.openInputStream(uri) ?: error("Unable to open the picked document")).use { readLimited(it, MAX_FILE_BYTES) }
        buildJsonObject { put("uri", uri.toString()); put("content", bytes.decodeToString()); put("bytes", bytes.size) }
    }

    private suspend fun writePickedFile(request: AndroidAgentHostCallRequest): JsonObject = withContext(Dispatchers.IO) {
        val uri = request.picked()
        val bytes = checkNotNull(request.arguments.text("content")) { "A write needs content" }.encodeToByteArray()
        require(bytes.size <= MAX_FILE_BYTES) { "Write exceeds the mobile file limit" }
        (context.contentResolver.openOutputStream(uri, "wt") ?: error("Unable to open the picked document for writing")).use { it.write(bytes) }
        buildJsonObject { put("uri", uri.toString()); put("bytes_written", bytes.size) }
    }

    private suspend fun accessClipboard(request: AndroidAgentHostCallRequest): JsonObject = withContext(Dispatchers.Main.immediate) {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        // A computer that runs the chat with an earlier Core says "text".
        val text = request.arguments.text("content") ?: request.arguments.text("text")
        if (text != null) {
            clipboard.setPrimaryClip(ClipData.newPlainText("Nola", text))
            buildJsonObject { put("written", true) }
        } else {
            val copied = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
            buildJsonObject { put("content", copied) }
        }
    }

    private suspend fun currentLocation(): JsonObject = withContext(Dispatchers.IO) {
        require(ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED) {
            "Location permission is not granted"
        }
        val manager = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
        val providers = manager.getProviders(true)
        val last = providers.mapNotNull { runCatching { manager.getLastKnownLocation(it) }.getOrNull() }.maxByOrNull { it.time }
        // Where the phone was last seen can be hours old, or unknown after a restart. Then look again.
        val location = last?.takeIf { System.currentTimeMillis() - it.time < FRESH_LOCATION_MS }
            ?: listOf(LocationManager.NETWORK_PROVIDER, LocationManager.GPS_PROVIDER).firstOrNull(providers::contains)?.let { provider ->
                withTimeoutOrNull(LOCATION_WAIT_MS) { manager.locate(provider) }
            } ?: last ?: error("The location of this phone is not available now")
        buildJsonObject {
            put("latitude", location.latitude); put("longitude", location.longitude)
            put("horizontal_accuracy_m", location.accuracy.toDouble())
            put("timestamp_iso", Instant.ofEpochMilli(location.time).toString())
        }
    }

    @android.annotation.SuppressLint("MissingPermission")
    private suspend fun LocationManager.locate(provider: String): Location? = suspendCancellableCoroutine { waiting ->
        val stop = android.os.CancellationSignal()
        waiting.invokeOnCancellation { stop.cancel() }
        LocationManagerCompat.getCurrentLocation(this, provider, stop, Runnable::run) { if (waiting.isActive) waiting.resume(it) }
    }

    private fun listCalendarEvents(request: AndroidAgentHostCallRequest): JsonObject {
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
        return buildJsonObject { put("events", JsonArray(events)); put("truncated", events.size == 200) }
    }

    private fun createCalendarEvent(request: AndroidAgentHostCallRequest): JsonObject {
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
        return buildJsonObject { put("created", true); put("id", ContentUris.parseId(uri).toString()) }
    }

    private fun writableCalendarId(): Long? = context.contentResolver.query(
        CalendarContract.Calendars.CONTENT_URI, arrayOf(CalendarContract.Calendars._ID),
        "${CalendarContract.Calendars.CALENDAR_ACCESS_LEVEL} >= ? AND ${CalendarContract.Calendars.DELETED} = 0 AND ${CalendarContract.Calendars.VISIBLE} = 1",
        arrayOf(CalendarContract.Calendars.CAL_ACCESS_CONTRIBUTOR.toString()), "${CalendarContract.Calendars.IS_PRIMARY} DESC",
    )?.use { if (it.moveToFirst()) it.getLong(0) else null }

    private fun AndroidAgentHostCallRequest.picked(): Uri =
        Uri.parse(uri ?: error("No document was picked")).also { require(it.scheme == "content") { "Only Android content URIs are accepted" } }

    private fun JsonObject.text(key: String): String? = this[key]?.jsonPrimitive?.contentOrNull
    private fun JsonObject.calendarInstant(isoKey: String, msKey: String): Instant? = text(isoKey)?.let {
        runCatching { OffsetDateTime.parse(it).toInstant() }.getOrElse { error("$isoKey must be ISO 8601 with a time zone") }
    } ?: text(msKey)?.toLongOrNull()?.let(Instant::ofEpochMilli)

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

/** Only public web addresses can be a data source: nothing on this phone or in its network. */
internal object AndroidMobileWebGuard {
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
}
