// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.llm.provider

import com.nola.data.remote.api.WebHostApiService
import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.*

/** Freeze one source and model for all segments of a summary or room routing request. */
internal class AuxiliaryHost(
    private val api: WebHostApiService,
    private val base: String,
    private val token: String,
    private val host: String,
    private val certificate: String,
) {
    private lateinit var profile: JsonObject

    private suspend fun call(action: String, request: JsonObject) =
        api.auxiliaryCommand(base, token, action, request, certificate).also {
            require(it.getValue("source_host_id").jsonPrimitive.content == host)
        }

    suspend fun prepare() {
        require(host.isNotBlank())
        profile = call("prepare", buildJsonObject { put("expected_host_id", host) })
        require(profile.getValue("ready").jsonPrimitive.boolean)
    }

    suspend fun invoke(
        operation: String,
        scenario: String,
        input: JsonObject,
        durationMs: Long,
        observe: suspend (JsonObject) -> Unit = {},
    ): JsonObject {
        val control = buildJsonObject {
            put("expected_host_id", host)
            put("expected_source_store_epoch", profile.getValue("source_store_epoch"))
            put("operation_id", operation)
            put("attempt_id", "$operation:physical")
        }
        val request = buildJsonObject {
            control.forEach { (key, value) -> put(key, value) }
            put("profile_id", profile.getValue("profile_id"))
            put("expected_profile_revision", profile.getValue("revision"))
            put("scenario", scenario)
            put("input_json", input.toString())
            put("maximum_duration_ms", durationMs)
        }
        suspend fun receipt(action: String): JsonObject {
            val response = call(action, if (action == "inspect") control else request)
            require(response["operation_id"] == control["operation_id"] &&
                response["attempt_id"] == control["attempt_id"] &&
                response["source_store_epoch"] == profile["source_store_epoch"])
            observe(response)
            return response.getValue("receipt").jsonObject
        }
        val admitted = receipt("admit")
        val final = if (admitted.getValue("operation").jsonObject["state"] != JsonPrimitive("ready")) {
            admitted
        } else try {
            receipt("invoke")
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // A lost response is not permission to submit a second physical request.
            receipt("inspect")
        }
        val attempt = final.getValue("attempt").jsonObject
        require(attempt["state"] == JsonPrimitive("succeeded"))
        return attempt.getValue("output").jsonObject
    }
}
