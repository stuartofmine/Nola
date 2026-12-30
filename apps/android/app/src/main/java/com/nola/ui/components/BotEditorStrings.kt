package com.nola.ui.components

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import com.nola.core.AndroidAgentPermissionMode
import java.util.Locale
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

internal fun Locale.nolaLanguageCode(): String = when (language) {
    "zh" -> if (script == "Hant" || country in setOf("TW", "HK", "MO")) "zh-Hant" else "zh-Hans"
    "pt" -> "pt-BR"
    "in", "id" -> "id"
    else -> language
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

/** What the permission settings are called on every client. */
internal class PermissionStrings(locale: Locale) : CatalogStrings(locale, "permissions", "securityPolicy") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
    fun mode(mode: AndroidAgentPermissionMode) = this("mode.${mode.wireValue}")
    fun explain(mode: AndroidAgentPermissionMode) = this("modeDesc.${mode.wireValue}")
}

internal class ConnectionStrings(locale: Locale, section: String) : CatalogStrings(locale, "relay-pairing", "connections.$section")

@Composable
internal fun rememberConnectionStrings(section: String): ConnectionStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale, section) { ConnectionStrings(locale, section) }
}

@Composable
internal fun rememberPermissionStrings(): PermissionStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { PermissionStrings(locale) }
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
