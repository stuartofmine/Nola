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

    protected open fun template(key: String): String = labels.getValue("$prefix.$key").jsonPrimitive.content

    operator fun invoke(key: String, vararg args: Pair<String, String>): String {
        return args.fold(template(key)) { value, (name, replacement) -> value.replace("{$name}", replacement) }
    }
}

internal class BotEditorStrings(locale: Locale) : CatalogStrings(locale, "bot-editor", "botEditor") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
}

/** Words for turning models on and off and for Bots beside the message field. */
internal class ModelChoiceStrings(locale: Locale) : CatalogStrings(locale, "model-choice", "modelChoice") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
}

/** Reply style and custom instructions, for all chats and for one. */
internal class AnsweringStrings(locale: Locale) : CatalogStrings(locale, "answering", "answering")

/** When Nola tells the person something, in the settings and as the channels of the system. */
internal class NoticeStrings(locale: Locale) : CatalogStrings(locale, "notices", "notice") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
}

/** Giving a built-in Skill its text back, and bringing removed ones back. */
internal class SkillWords(locale: Locale) : CatalogStrings(locale, "skills", "skills")

internal class WorkerPairingStrings(locale: Locale) : CatalogStrings(locale, "worker-pairing", "verifyRuntime") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])

    private val connections by lazy { ConnectionStrings(locale) }

    override fun template(key: String): String {
        val text = super.template(key)
        val role = when (key) {
            "pairGuideMac", "pairGuideWindows" -> "worker.roleWorkerTitle"
            "workerIntro" -> "worker.roleHostTitle"
            else -> return text
        }
        val path = this("pairingPath", "0" to "Nola", "1" to connections("tabTitle"),
            "2" to connections("nav.workerPairing"), "3" to connections(role))
        return text.replace("{0}", path)
    }
}

/** What the permission settings are called on every client. */
internal class PermissionStrings(locale: Locale) : CatalogStrings(locale, "permissions", "securityPolicy") {
    constructor(context: Context) : this(context.resources.configuration.locales[0])
    fun mode(mode: AndroidAgentPermissionMode) = this("mode.${mode.wireValue}")
    fun explain(mode: AndroidAgentPermissionMode) = this("modeDesc.${mode.wireValue}")
}

internal class ConnectionStrings(locale: Locale, section: String? = null) :
    CatalogStrings(locale, "relay-pairing", if (section == null) "connections" else "connections.$section")

@Composable
internal fun rememberConnectionStrings(section: String): ConnectionStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale, section) { ConnectionStrings(locale, section) }
}

@Composable
internal fun rememberModelChoiceStrings(): ModelChoiceStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { ModelChoiceStrings(locale) }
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

@Composable
internal fun rememberNoticeStrings(): NoticeStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { NoticeStrings(locale) }
}

@Composable
internal fun rememberSkillWords(): SkillWords {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { SkillWords(locale) }
}

@Composable
internal fun rememberAnsweringStrings(): AnsweringStrings {
    val locale = LocalConfiguration.current.locales[0]
    return remember(locale) { AnsweringStrings(locale) }
}
