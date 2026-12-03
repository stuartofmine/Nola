// SPDX-License-Identifier: Apache-2.0
package com.nola.data.remote.api

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.long
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Test

class WebHostChatHistoryUiSurfaceTest {

    private fun surface(
        id: String,
        revision: Long? = null,
        phase: String = "ready",
        generation: Long = 1L,
        nestedIdentity: Boolean = true,
        summary: String = "s-$id",
    ): JsonObject = buildJsonObject {
        if (nestedIdentity) {
            put(
                "identity",
                buildJsonObject {
                    put("surface_id", JsonPrimitive(id))
                    put("generation", JsonPrimitive(generation))
                },
            )
        } else {
            put("surface_id", JsonPrimitive(id))
            put("generation", JsonPrimitive(generation))
        }
        if (revision != null) put("revision", JsonPrimitive(revision))
        put("phase", JsonPrimitive(phase))
        put("summary", JsonPrimitive(summary))
    }

    @Test
    fun deduplicateKeepsHighestRevisionAndFiltersDeleted() {
        val raw = listOf(
            surface("form-1", revision = 1, phase = "ready", summary = "v1"),
            surface("form-2", revision = 1, phase = "ready", summary = "to-delete-v1"),
            surface("form-1", revision = 3, phase = "ready", summary = "v3"),
            surface("form-1", revision = 2, phase = "ready", summary = "stale-v2"),
            surface("form-2", revision = 2, phase = "deleted", summary = "deleted-v2"),
            surface("form-3", revision = 1, phase = "ready", nestedIdentity = false, summary = "top-level"),
        )

        val deduped = deduplicateWebHostUiSurfaces(raw)
        assertEquals(2, deduped.size)
        assertEquals("v3", deduped[0]["summary"]?.jsonPrimitive?.content)
        assertEquals(3L, deduped[0]["revision"]?.jsonPrimitive?.long)
        assertEquals("top-level", deduped[1]["summary"]?.jsonPrimitive?.content)
    }

    @Test
    fun decodeWebHostChatHistoryDeduplicatesMultiTurnSurfaces() {
        val hostId = "host-1"
        val remoteId = "conv-remote"
        val progress = buildJsonObject {
            put("source_host_id", JsonPrimitive(hostId))
            put("conversationId", JsonPrimitive(remoteId))
            put("active", JsonPrimitive(false))
        }
        val envelope = buildJsonObject {
            put("source_host_id", JsonPrimitive(hostId))
            put(
                "result",
                buildJsonObject {
                    put("conversationId", JsonPrimitive(remoteId))
                    put(
                        "messages",
                        buildJsonArray {
                            add(
                                buildJsonObject {
                                    put("id", JsonPrimitive("m1"))
                                    put("seq", JsonPrimitive(1L))
                                    put("role", JsonPrimitive("assistant"))
                                    put("content", JsonPrimitive("turn 1"))
                                    put("createdAtMs", JsonPrimitive(1000L))
                                    put(
                                        "uiSurfaces",
                                        JsonArray(listOf(surface("surf-a", revision = 1, summary = "turn1"))),
                                    )
                                },
                            )
                            add(
                                buildJsonObject {
                                    put("id", JsonPrimitive("m2"))
                                    put("seq", JsonPrimitive(2L))
                                    put("role", JsonPrimitive("assistant"))
                                    put("content", JsonPrimitive("turn 2"))
                                    put("createdAtMs", JsonPrimitive(2000L))
                                    put(
                                        "uiSurfaces",
                                        JsonArray(
                                            listOf(
                                                surface("surf-a", revision = 2, summary = "turn2"),
                                                surface("surf-b", revision = 1, phase = "deleted"),
                                            ),
                                        ),
                                    )
                                },
                            )
                        },
                    )
                },
            )
        }

        val history = decodeWebHostChatHistory("local-1", remoteId, hostId, progress, envelope)
        assertEquals(1, history.surfaces.size)
        assertEquals("turn2", history.surfaces.single()["summary"]?.jsonPrimitive?.content)
        assertEquals(2L, history.surfaces.single()["revision"]?.jsonPrimitive?.long)
    }
}
