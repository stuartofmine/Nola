// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import java.util.Locale

/** The same rule as `Extent::covers` in Core. */
internal fun ComposerCommandExtent.covers(argument: String): Boolean = when (this) {
    ComposerCommandExtent.never -> false
    ComposerCommandExtent.alone -> argument.isEmpty() || argument == "list"
    ComposerCommandExtent.always -> true
}

internal fun ComposerCommand.runsInCore(argument: String): Boolean = !opensScreen.covers(argument)

internal val ComposerCommand.acceptsArgument: Boolean get() = usage.isNotEmpty()

/** A menu writes these into the composer. The others run as soon as they are chosen. */
internal val ComposerCommand.needsArgument: Boolean get() = usage.firstOrNull()?.startsWith('<') == true

internal fun ComposerCommand.startsWith(typed: String): Boolean = name.startsWith(typed) || aliases.any { it.startsWith(typed) }

internal fun ComposerCommand.Companion.localeIndex(locale: Locale): Int {
    val language = when (locale.language) {
        "zh" -> if (locale.script == "Hant" || (locale.script.isEmpty() && locale.country in listOf("HK", "MO", "TW"))) "zh-Hant" else "zh-Hans"
        "pt" -> "pt-BR"
        "in", "id" -> "id"
        else -> locale.language
    }
    return locales.indexOf(language).coerceAtLeast(0)
}

internal fun ComposerCommand.validationError(running: Boolean, hasConversation: Boolean, localeIndex: Int, argument: String = ""): String? =
    when {
        running && !duringReply.covers(argument) -> ComposerCommand.busyCopy[localeIndex]
        !hasConversation && requiresConversation -> ComposerCommand.selectConversationCopy[localeIndex]
        else -> null
    }

internal fun ComposerCommand.Companion.query(text: String): String? =
    text.takeIf { it.startsWith('/') && it.drop(1).none { char -> char.isWhitespace() || char == '/' } }
        ?.drop(1)?.lowercase()

internal fun ComposerCommand.Companion.parse(text: String): Pair<ComposerCommand?, String>? {
    if (!text.startsWith('/') || text.startsWith("//")) return null
    val end = text.indexOfFirst(Char::isWhitespace).let { if (it < 0) text.length else it }
    val token = text.substring(1, end).lowercase()
    if ('/' in token) return null
    val command = ComposerCommand.entries.find { it.name == token || token in it.aliases }
    val argument = text.substring(end).trim()
    return Pair(command?.takeIf { it.acceptsArgument || argument.isEmpty() }, argument)
}
