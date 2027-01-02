package com.nola.domain.model

/** Product configuration bounds; actual provider/engine limits are separate. */
object ModelParameterLimits {
    val outputTokens = 64..1_000_000
    val remoteContextTokens = 512..4_000_000

    fun validatedOutputTokens(value: Int): Int {
        require(value in outputTokens) { "Output token limit must be in $outputTokens" }
        return value
    }
}

/** The size of a context window, as `nola_types::context_size` writes it: 200000 is 200K, 131072 is 128K, 1048576 is 1M. */
internal fun contextSize(tokens: Long): String {
    val base = if (tokens % 1_000 != 0L && tokens % 1_024 == 0L) 1_024L else 1_000L
    if (tokens < base) return tokens.coerceAtLeast(0).toString()
    if (tokens < base * base) return "${(tokens + base / 2) / base}K"
    val tenths = (tokens * 10 + base * base / 2) / (base * base)
    return if (tenths % 10 == 0L) "${tenths / 10}M" else "${tenths / 10}.${tenths % 10}M"
}
