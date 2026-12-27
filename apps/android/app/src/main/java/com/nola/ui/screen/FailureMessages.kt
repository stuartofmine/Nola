// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen

/**
 * Turns a thrown exception into a short, user-presentable detail line. Secrets (API keys, tokens)
 * supplied by the caller are redacted, control characters are removed and the length is bounded.
 * Returns null when the exception carries no useful message.
 */
internal fun sanitizedFailureDetail(error: Throwable, secrets: Collection<String> = emptyList(), maxLength: Int = 240): String? {
    var text = (error.localizedMessage ?: error.message).orEmpty()
    secrets.map { it.trim() }.filter { it.length >= 4 }.forEach { text = text.replace(it, "•••") }
    text = text.replace(Regex("(?i)(bearer\\s+)[A-Za-z0-9._~+/=-]{8,}"), "$1•••")
        .replace(Regex("(?i)(api[_-]?key|token|secret)=([^&\\s]+)"), "$1=•••")
        .filter { !it.isISOControl() || it == ' ' }
        .trim()
    if (text.isEmpty()) return null
    return if (text.length > maxLength) text.take(maxLength - 1) + "…" else text
}

/** `base` alone when no detail is available, otherwise `base: detail`. */
internal fun failureMessageWithDetail(base: String, error: Throwable, secrets: Collection<String> = emptyList()): String =
    sanitizedFailureDetail(error, secrets)?.let { "$base: $it" } ?: base
