package com.nola.ui.components

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import java.util.Locale
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

internal fun Locale.nolaLanguageCode(): String = when {
    language != "zh" -> language
    script == "Hant" || country in setOf("TW", "HK", "MO") -> "zh-Hant"
    else -> "zh-Hans"
}

internal abstract class CatalogStrings(locale: Locale, resourceName: String, private val prefix: String) {
    companion object {
        private val catalogs = mutableMapOf<String, kotlinx.serialization.json.JsonObject>()

        private fun load(resourceName: String) = synchronized(catalogs) {
            catalogs.getOrPut(resourceName) {
                val resource = requireNotNull(CatalogStrings::class.java.getResourceAsStream("/$resourceName.json"))
                resource.bufferedReader().use { Json.parseToJsonElement(it.readText()).jsonObject }
            }
        }
    }

    private val labels = load(resourceName).let { (it[locale.nolaLanguageCode()] ?: it.getValue("en")).jsonObject }

    operator fun invoke(key: String, vararg args: Pair<String, String>): String {
        val template = labels.getValue("$prefix.$key").jsonPrimitive.content
        return args.fold(template) { value, (name, replacement) -> value.replace("{$name}", replacement) }
    }
}

internal class BotEditorStrings(locale: Locale) : CatalogStrings(locale, "bot-editor", "botEditor") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
}

internal class WorkerPairingStrings(locale: Locale) : CatalogStrings(locale, "worker-pairing", "verifyRuntime") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
}

internal class HostNoticeStrings(locale: Locale) : CatalogStrings(locale, "relay-pairing", "connections.host")

@Composable
internal fun rememberHostNoticeStrings(): HostNoticeStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { HostNoticeStrings(locale) }
}

@Composable
internal fun rememberWorkerPairingStrings(): WorkerPairingStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { WorkerPairingStrings(locale) }
}

@Composable
internal fun rememberBotEditorStrings(): BotEditorStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { BotEditorStrings(locale) }
}
