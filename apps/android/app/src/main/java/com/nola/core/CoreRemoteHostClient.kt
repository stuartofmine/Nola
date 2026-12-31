// SPDX-License-Identifier: AGPL-3.0-only
@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import com.nola.data.remote.DiscoveredLanHost
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.buffer
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

sealed interface CoreRemoteSseEvent {
    data class Connected(val status: Int) : CoreRemoteSseEvent
    data class Frame(
        val event: String,
        val id: String?,
        val data: JsonElement?,
        val rawData: String,
    ) : CoreRemoteSseEvent

    data class Reconnecting(val attempt: Int, val delayMs: Long, val reason: String) : CoreRemoteSseEvent
    data class Completed(val lastEventId: String?, val cancelled: Boolean) : CoreRemoteSseEvent
    data class Error(
        val status: Int,
        val message: String,
        val canonicalError: CanonicalError?,
        val cancelled: Boolean,
    ) : CoreRemoteSseEvent
}

/**
 * Unified Android bridge to Rust Core's Paired/Remote Host HTTP+SSE transport,
 * UDP LAN host discovery, and Automation cron/recurrence planner.
 */
object CoreRemoteHostClient {
    private val json = NolaJson.Default

    val isAvailable: Boolean
        get() = AgentCoreNative.isRemoteHostAvailable

    suspend fun request(
        baseUrl: String,
        path: String,
        method: String = "GET",
        accessToken: String? = null,
        headers: Map<String, String> = emptyMap(),
        query: Map<String, String> = emptyMap(),
        body: JsonElement? = null,
        timeoutSecs: Int = 30,
    ): JsonObject? = withContext(Dispatchers.IO) {
        if (!isAvailable) return@withContext null
        val payload = buildJsonObject {
            put("base_url", baseUrl)
            put("path", path)
            put("method", method)
            put("timeout_secs", timeoutSecs)
            if (!accessToken.isNullOrBlank()) put("access_token", accessToken)
            if (headers.isNotEmpty()) {
                put("headers", buildJsonObject { headers.forEach { (k, v) -> put(k, v) } })
            }
            if (query.isNotEmpty()) {
                put("query", buildJsonObject { query.forEach { (k, v) -> put(k, v) } })
            }
            if (body != null) put("body", body)
        }
        val raw = runCatching {
            AgentCoreNative.nativeRemoteHostRequest(payload.toString().toByteArray(Charsets.UTF_8))
        }.getOrNull() ?: return@withContext null
        runCatching { json.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject }.getOrNull()
    }

    fun streamSse(
        baseUrl: String,
        path: String = "",
        method: String = "GET",
        accessToken: String? = null,
        headers: Map<String, String> = emptyMap(),
        body: JsonElement? = null,
        lastEventId: String? = null,
        autoReconnect: Boolean = false,
        pollWaitMs: Int = 200,
    ): Flow<CoreRemoteSseEvent> = flow {
        check(isAvailable) { "Rust Core remote host SSE bridge is unavailable" }
        val payload = buildJsonObject {
            put("base_url", baseUrl)
            put("path", path)
            put("method", method)
            put("auto_reconnect", autoReconnect)
            if (!accessToken.isNullOrBlank()) put("access_token", accessToken)
            if (!lastEventId.isNullOrBlank()) put("last_event_id", lastEventId)
            if (headers.isNotEmpty()) {
                put("headers", buildJsonObject { headers.forEach { (k, v) -> put(k, v) } })
            }
            if (body != null) put("body", body)
        }
        val handle = AgentCoreNative.nativeRemoteHostStreamStart(
            payload.toString().toByteArray(Charsets.UTF_8),
        )
        check(handle != 0L) { "Failed to open Core remote host SSE stream" }
        try {
            var lastActivityAtMs = System.nanoTime() / 1_000_000L
            val maxIdleTimeoutMs = 90_000L
            while (true) {
                currentCoroutineContext().ensureActive()
                val raw = AgentCoreNative.nativeRemoteHostStreamPoll(handle, pollWaitMs) ?: break
                val obj = runCatching {
                    json.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject
                }.getOrNull() ?: continue
                when (obj["kind"]?.jsonPrimitive?.contentOrNull) {
                    "idle" -> {
                        val nowMs = System.nanoTime() / 1_000_000L
                        if (nowMs - lastActivityAtMs >= maxIdleTimeoutMs) {
                            emit(
                                CoreRemoteSseEvent.Error(
                                    status = 504,
                                    message = "Remote stream timed out while idle",
                                    canonicalError = null,
                                    cancelled = false,
                                ),
                            )
                            break
                        }
                        continue
                    }
                    "keepalive" -> {
                        lastActivityAtMs = System.nanoTime() / 1_000_000L
                        continue
                    }
                    "eof" -> break
                    "connected" -> {
                        lastActivityAtMs = System.nanoTime() / 1_000_000L
                        emit(
                            CoreRemoteSseEvent.Connected(obj["status"]?.jsonPrimitive?.intOrNull ?: 200),
                        )
                    }
                    "sse_event" -> {
                        lastActivityAtMs = System.nanoTime() / 1_000_000L
                        emit(
                            CoreRemoteSseEvent.Frame(
                                event = obj["event"]?.jsonPrimitive?.contentOrNull ?: "message",
                                id = obj["id"]?.jsonPrimitive?.contentOrNull,
                                data = obj["data"],
                                rawData = obj["raw_data"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            ),
                        )
                    }
                    "reconnecting" -> emit(
                        CoreRemoteSseEvent.Reconnecting(
                            attempt = obj["attempt"]?.jsonPrimitive?.intOrNull ?: 1,
                            delayMs = obj["delay_ms"]?.jsonPrimitive?.contentOrNull?.toLongOrNull() ?: 500L,
                            reason = obj["reason"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        ),
                    )
                    "completed" -> {
                        emit(
                            CoreRemoteSseEvent.Completed(
                                lastEventId = obj["last_event_id"]?.jsonPrimitive?.contentOrNull,
                                cancelled = obj["cancelled"]?.jsonPrimitive?.booleanOrNull == true,
                            ),
                        )
                        break
                    }
                    "error" -> {
                        val canon = (obj["canonical_error"] as? JsonObject)?.let {
                            CanonicalErrorParser.parseFromJsonObject(it)
                        }
                        emit(
                            CoreRemoteSseEvent.Error(
                                status = obj["status"]?.jsonPrimitive?.intOrNull ?: 0,
                                message = obj["error"]?.jsonPrimitive?.contentOrNull ?: "Remote SSE error",
                                canonicalError = canon,
                                cancelled = obj["cancelled"]?.jsonPrimitive?.booleanOrNull == true,
                            ),
                        )
                        break
                    }
                }
            }
        } finally {
            AgentCoreNative.nativeRemoteHostStreamCancel(handle)
            AgentCoreNative.nativeRemoteHostStreamFree(handle)
        }
    }.buffer(1).flowOn(Dispatchers.IO)

    fun discoverLanHosts(timeoutMs: Int = 900, targetAddr: String? = null): List<DiscoveredLanHost> {
        if (!isAvailable) return emptyList()
        val payload = buildJsonObject {
            put("timeout_ms", timeoutMs)
            if (!targetAddr.isNullOrBlank()) put("target_addr", targetAddr)
        }
        val raw = runCatching {
            AgentCoreNative.nativeLanDiscover(payload.toString().toByteArray(Charsets.UTF_8))
        }.getOrNull() ?: return emptyList()
        val obj = runCatching {
            json.parseToJsonElement(raw.toString(Charsets.UTF_8)) as? JsonObject
        }.getOrNull() ?: return emptyList()
        val hosts = obj["hosts"] as? JsonArray ?: return emptyList()
        return hosts.mapNotNull { elem ->
            val h = elem as? JsonObject ?: return@mapNotNull null
            val hostId = h["host_id"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
                ?: return@mapNotNull null
            val origin = h["origin"]?.jsonPrimitive?.contentOrNull?.trim()?.takeIf { it.isNotEmpty() }
                ?: return@mapNotNull null
            val name = h["name"]?.jsonPrimitive?.contentOrNull?.trim()?.ifEmpty { hostId } ?: hostId
            val port = h["port"]?.jsonPrimitive?.intOrNull ?: return@mapNotNull null
            val version = h["version"]?.jsonPrimitive?.contentOrNull
            val tailcat = h["tailcat"]?.jsonPrimitive?.booleanOrNull == true
            DiscoveredLanHost(
                id = hostId,
                serviceName = hostId,
                displayName = name,
                hostId = hostId,
                origin = origin,
                port = port,
                tailcatAvailable = tailcat,
                protocolVersion = version,
            )
        }
    }
}
