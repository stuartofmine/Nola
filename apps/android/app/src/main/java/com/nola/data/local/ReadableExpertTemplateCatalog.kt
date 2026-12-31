// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable
data class ReadableExpertTemplateChoice(val id: String, val name: String, val builtin: Boolean = false)
@Serializable
data class ReadableExpertTemplateCatalog(val revision: Long?, val templates: List<ReadableExpertTemplateChoice>)

/** Names only, from Core. */
internal fun AndroidApplicationRuntime.readableExpertTemplates(): ReadableExpertTemplateCatalog =
    com.nola.core.NolaJson.Default.decodeFromJsonElement(executeQuery(buildJsonObject {
        put("type", "agent_room"); put("command", buildJsonObject { put("type", "readable_templates") })
    }))
