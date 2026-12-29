// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable
data class ReadableExpertTemplateChoice(val id: String, val name: String, val builtin: Boolean = false)
@Serializable
data class ReadableExpertTemplateCatalog(val revision: Long?, val templates: List<ReadableExpertTemplateChoice>)

/** Names only. The authenticated native factory supplies the installation actor;
 * Core owns catalog parsing, real authorization time and ReadContent policy. */
internal fun AndroidApplicationRuntime.readableExpertTemplates(): ReadableExpertTemplateCatalog =
    expertHostFactory.readableTemplates()
