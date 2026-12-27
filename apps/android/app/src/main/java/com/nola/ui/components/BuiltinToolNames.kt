package com.nola.ui.components

import java.util.Locale
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

internal object BuiltinToolNames {
    private fun readCatalog(file: String) = requireNotNull(javaClass.getResourceAsStream(file))
        .bufferedReader().use { Json.parseToJsonElement(it.readText()).jsonObject }

    private val catalog by lazy { readCatalog("/tool-names.json") }
    private val placeholder = Regex("""\{([1-9][0-9]*)\}""")
    private val summaries by lazy {
        readCatalog("/tool-summaries.json").mapValues { (_, entries) ->
            entries.jsonArray.mapNotNull { entry ->
                val rule = entry.jsonObject
                // One unsupported ICU pattern should only disable that translation.
                val pattern = try {
                    Regex(rule.getValue("pattern").jsonPrimitive.content)
                } catch (_: java.util.regex.PatternSyntaxException) {
                    return@mapNotNull null
                }
                pattern to rule.getValue("labels").jsonObject
            }
        }
    }

    // Only Core's summary field is eligible. Never apply name aliases or rescan a
    // replacement, since captured paths and other values can contain braces.
    fun summary(id: String, original: String, locale: Locale): String {
        if (original.isEmpty() || original.length > 4096) return original
        for (key in listOf(id, "*")) {
            for ((pattern, labels) in summaries[key].orEmpty()) {
                val match = pattern.matchEntire(original) ?: continue
                val template = (labels[locale.nolaLanguageCode()] ?: labels["en"])?.jsonPrimitive?.content ?: return original
                return placeholder.replace(template) { slot ->
                    slot.groupValues[1].toIntOrNull()?.let { match.groupValues.getOrNull(it) }.orEmpty()
                }
            }
        }
        return original
    }

    fun label(id: String, title: String?, locale: Locale): String? {
        val key = id.trim().lowercase(Locale.ROOT).replace(Regex("[\\s-]+"), "_")
        val aliases = catalog.getValue("aliases").jsonObject
        val canonical = aliases[key]?.jsonPrimitive?.content ?: key
        val labels = catalog.getValue("labels").jsonObject[canonical]?.jsonObject ?: return null
        val declared = title.orEmpty().trim()
        val titleKey = declared.lowercase(Locale.ROOT).replace(' ', '_').replace('-', '_')
        if (declared.isNotEmpty() && declared != "Tool" &&
            (aliases[titleKey]?.jsonPrimitive?.content ?: titleKey) != canonical &&
            labels.values.none { it.jsonPrimitive.content == declared }) return null
        val language = locale.nolaLanguageCode()
        return (labels[language] ?: labels.getValue("en")).jsonPrimitive.content
    }
}
