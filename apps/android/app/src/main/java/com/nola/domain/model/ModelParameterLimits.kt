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
internal fun contextSize(tokens: Long): String = tokenCount(tokens, tokens)

/** A count of tokens, as `nola_types::token_count` writes it. The window says how much a K is: 65536 of 131072 is 64K of 128K. */
internal fun tokenCount(tokens: Long, window: Long): String {
    val count = tokens.coerceAtLeast(0)
    val base = if (window % 1_000 != 0L && window % 1_024 == 0L) 1_024L else 1_000L
    if (count < base) return count.toString()
    val (unit, letter) = if ((count + base / 2) / base < base) base to "K" else base * base to "M"
    val tenths = (count * 10 + unit / 2) / unit
    return (if (tenths < 100 && tenths % 10 != 0L) "${tenths / 10}.${tenths % 10}" else "${(count + unit / 2) / unit}") + letter
}
