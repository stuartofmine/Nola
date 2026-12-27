// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import java.util.Locale

internal fun ComposerCommand.runsInCore(argument: String): Boolean = when (this) {
    ComposerCommand.model, ComposerCommand.plan -> argument.isNotEmpty()
    ComposerCommand.command, ComposerCommand.search, ComposerCommand.permissions,
    ComposerCommand.goal, ComposerCommand.experts, ComposerCommand.resources, ComposerCommand.stop,
    ComposerCommand.now, ComposerCommand.btw -> false
    else -> true
}

internal fun ComposerCommand.Companion.localeIndex(locale: Locale): Int {
    val language = when {
        locale.language != "zh" -> locale.language
        locale.script == "Hant" || (locale.script.isEmpty() && locale.country in listOf("HK", "MO", "TW")) -> "zh-Hant"
        else -> "zh-Hans"
    }
    return locales.indexOf(language).coerceAtLeast(0)
}

internal fun ComposerCommand.validationError(running: Boolean, hasConversation: Boolean, localeIndex: Int): String? =
    when {
        running && !allowMidRun -> ComposerCommand.busyCopy[localeIndex]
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
    val command = if (token == "commands") ComposerCommand.command else ComposerCommand.entries.find { it.name == token }
    val argument = text.substring(end).trim()
    return Pair(command?.takeIf { it.acceptsArgument || argument.isEmpty() }, argument)
}
