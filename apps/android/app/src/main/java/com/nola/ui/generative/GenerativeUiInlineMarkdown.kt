package com.nola.ui.generative

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration

private val INLINE_MARKS = Regex("""\\([\\*_`\[\]])|`([^`\n]+)`|\*\*(?=\S)(.+?)(?<=\S)\*\*|(?<![\w*])[*_](?=\S)([^*_\n]+?)(?<=\S)[*_](?![\w*])|\[([^\]\n]+)]\((https?://[^\s)]+)\)""")

/** Bold, italic, code and links in the words of an interface, as the Web and the Mac show them. */
@Composable
internal fun inlineMarkdown(text: String): AnnotatedString {
    val link = SpanStyle(color = MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline)
    return remember(text, link) { buildAnnotatedString { appendInline(text, link) } }
}

private fun AnnotatedString.Builder.appendInline(text: String, link: SpanStyle) {
    var at = 0
    for (mark in INLINE_MARKS.findAll(text)) {
        append(text, at, mark.range.first)
        at = mark.range.last + 1
        val (escaped, code, bold, italic, label) = mark.destructured
        when {
            escaped.isNotEmpty() -> append(escaped)
            code.isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace)) { append(code) }
            bold.isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { appendInline(bold, link) }
            italic.isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { appendInline(italic, link) }
            else -> withLink(LinkAnnotation.Url(mark.groupValues[6], TextLinkStyles(link))) { append(label) }
        }
    }
    append(text, at, text.length)
}
