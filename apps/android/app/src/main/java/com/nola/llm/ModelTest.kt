// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.llm

import com.nola.core.AgentCoreNative
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import java.io.EOFException
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** One question to a model, outside any chat, with the settings it has in a chat. Gives the whole answer so far each time it grows. */
internal fun AndroidApplicationRuntime.askModel(route: JsonObject, question: String): Flow<String> = flow {
    check(AgentCoreNative.isLlmStreamAvailable)
    val handle = startModelStream(buildJsonObject {
        route.forEach { (key, value) -> put(key, value) }
        put("locale", Locale.getDefault().toLanguageTag())
        put("question", question)
    }.toString().encodeToByteArray())
    check(handle != 0L)
    try {
        var answer = ""
        while (true) {
            currentCoroutineContext().ensureActive()
            val raw = AgentCoreNative.nativeLlmStreamPoll(handle, 100) ?: throw EOFException()
            val event = NolaJson.Lenient.decodeFromString<JsonObject>(raw.decodeToString())
            when (event.str("kind")) {
                "text_delta" -> { answer += event.str("text").orEmpty(); emit(answer) }
                // Core asks again after a broken connection, so the answer starts over.
                "stream_reset" -> answer = ""
                "completed" -> { event.str("content")?.takeIf { it.isNotEmpty() && it != answer }?.let { emit(it) }; break }
                "error" -> error(event.str("message").orEmpty())
                "eof" -> throw EOFException()
            }
        }
    } finally {
        AgentCoreNative.nativeLlmStreamCancel(handle)
        AgentCoreNative.nativeLlmStreamFree(handle)
    }
}.flowOn(Dispatchers.IO)
