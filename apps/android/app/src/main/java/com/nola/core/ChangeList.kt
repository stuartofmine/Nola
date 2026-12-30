// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/** Changed files as Core reads them from Git, with every word in the language of the reader. */
@Serializable
data class ChangeList(
    val count: Int = 0,
    val added: Int = 0,
    val removed: Int = 0,
    val summary: String = "",
    val groups: List<Group> = emptyList(),
) {
    @Serializable
    data class Group(val id: String, val label: String = "", val files: List<ChangedFile> = emptyList())

    companion object {
        fun decode(raw: JsonObject?): ChangeList? = raw?.let { read(serializer(), it) }
        fun files(raw: JsonElement?): List<ChangedFile>? = raw?.let { read(ListSerializer(ChangedFile.serializer()), it) }
        private fun <T> read(type: kotlinx.serialization.KSerializer<T>, raw: JsonElement): T? =
            runCatching { NolaJson.Default.decodeFromJsonElement(type, raw) }.getOrNull()
    }
}

@Serializable
data class ChangedFile(
    val id: String,
    val path: String,
    val name: String,
    val folder: String = "",
    val from: String? = null,
    val mark: String = "",
    val tone: String = "",
    val state: String = "",
    val note: String? = null,
    val added: Int = 0,
    val removed: Int = 0,
    val patch: String = "",
)
