package com.nola.data.local

import com.nola.data.repository.expertRoleText
import com.nola.domain.model.SkillKind
import com.nola.domain.model.UploadedContent
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long

/** For display. Editors, mentions and requests keep the saved texts. */
internal fun UploadedContent.shownName(language: String): String = shownText("display_name", language) ?: name
internal fun UploadedContent.shownDescription(language: String): String = shownText("summary", language) ?: description

private fun UploadedContent.shownText(field: String, language: String): String? =
    ((canonicalSkillRecord?.get("localized") as? JsonObject)?.get(field) as? JsonObject)
        ?.let { copy -> expertRoleText(copy.mapValues { it.value.jsonPrimitive.content }, language) }
        ?.ifBlank { null }

private fun UploadedContent.skillField(field: String): JsonElement? = canonicalSkillRecord?.get(field)
internal val UploadedContent.isBuiltInSkill: Boolean get() = skillField("source")?.jsonPrimitive?.contentOrNull == "built_in"
/** The person rewrote a text that Nola ships. */
internal val UploadedContent.isRewrittenSkill: Boolean get() = !(skillField("edited") as? JsonArray).isNullOrEmpty()
internal val UploadedContent.skillKind: String? get() = skillField("category")?.jsonPrimitive?.contentOrNull

internal fun SkillKind.title(language: String): String = expertRoleText(titles, language)

internal data class SkillCatalog(val skills: List<UploadedContent>, val kinds: List<SkillKind>, val removedBuiltIns: Int)

/** A malformed projection is an error, never a partially successful catalog. */
internal fun decodeSkillCatalog(value: JsonObject) = SkillCatalog(
    skills = value.getValue("skills").jsonArray.map { decodeSkill(it.jsonObject) },
    kinds = value.getValue("categories").jsonArray.map { kind ->
        SkillKind(kind.jsonObject.getValue("id").jsonPrimitive.content, kind.jsonObject.getValue("icon").jsonPrimitive.content,
            kind.jsonObject.getValue("title").jsonObject.mapValues { it.value.jsonPrimitive.content })
    },
    removedBuiltIns = value.getValue("removed_built_ins").jsonPrimitive.int,
)

private fun decodeSkill(editor: JsonObject): UploadedContent {
    val record = editor.getValue("record").jsonObject
    val revision = editor.getValue("revision").jsonPrimitive.long
    require(revision > 0) { "Skill editor revision must be positive" }
    fun text(field: String) = record.getValue(field).jsonPrimitive.content
    return UploadedContent(
        canonicalRevision = revision, canonicalSkillRecord = record,
        name = text("display_name"), content = text("instructions_text"), description = text("summary"),
        enabled = text("enabled").toBooleanStrict(), version = text("version"),
        // For display. Editors use the whole record and never send this list back to Core.
        requiredTools = record.getValue("required_tools").jsonArray.map { it.jsonObject }
            .filter { it.getValue("provider").jsonPrimitive.content == "builtin" }.map { it.getValue("tool_name").jsonPrimitive.content },
        resourceId = text("id").also { require(it.isNotBlank()) },
    )
}
