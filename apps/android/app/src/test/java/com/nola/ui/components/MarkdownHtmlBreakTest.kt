package com.nola.ui.components

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test

class MarkdownHtmlBreakTest {
    @Test
    fun normalizeHtmlLineBreaks_convertsBrVariantsToNewlines() {
        assertEquals(
            "Line 1\nLine 2\nLine 3\nLine 4\nLine 5",
            normalizeHtmlLineBreaks("Line 1<br>Line 2<br/>Line 3<br />Line 4<BR>Line 5"),
        )
        assertEquals(
            "第一行\n第二行",
            normalizeHtmlLineBreaks("第一行<Br  />第二行"),
        )
    }

    @Test
    fun normalizeHtmlLineBreaks_preservesPlainTextAndNonBrTags() {
        val plain = "Plain text without any angle brackets"
        assertEquals(plain, normalizeHtmlLineBreaks(plain))

        val otherTags = "Keep <div> and <bravo> and a < b intact"
        assertEquals(otherTags, normalizeHtmlLineBreaks(otherTags))
    }

    @Test
    fun normalizeHtmlLineBreaks_preservesInlineCodeSpans() {
        assertEquals(
            "Use `<br>` or ``<br />`` in HTML\nNext line",
            normalizeHtmlLineBreaks("Use `<br>` or ``<br />`` in HTML<br>Next line"),
        )
        assertEquals(
            "Triple ```<br>``` stays literal\nAfter",
            normalizeHtmlLineBreaks("Triple ```<br>``` stays literal<br/>After"),
        )
    }

    @Test
    fun normalizeHtmlLineBreaks_preservesFencedCodeBlocks() {
        val backtickFence = """
            Before<br>Line
            ```html
            <div>Hello<br>World<br /></div>
            ```
            After<BR/>Line
        """.trimIndent()
        assertEquals(
            """
            Before
            Line
            ```html
            <div>Hello<br>World<br /></div>
            ```
            After
            Line
            """.trimIndent(),
            normalizeHtmlLineBreaks(backtickFence),
        )

        val tildeFence = """
            Intro<br />Text
            ~~~html
            <p>Keep<BR>This</p>
            ~~~
            Outro<br>End
        """.trimIndent()
        assertEquals(
            """
            Intro
            Text
            ~~~html
            <p>Keep<BR>This</p>
            ~~~
            Outro
            End
            """.trimIndent(),
            normalizeHtmlLineBreaks(tildeFence),
        )
    }

    @Test
    fun parseMarkdownBlocks_normalizesHtmlBreaksInTableCellsWhilePreservingInlineCode() {
        val markdown = """
            | Item<br>Name | Notes | Literal Tag |
            | --- | --- | --- |
            | Alpha<br>Beta | One<br/>Two<br />Three | Use `<br>` here |
            | Gamma<BR>Delta | Plain cell | ``<br />`` and<br>break |
        """.trimIndent()

        val table = parseMarkdownBlocks(markdown)
            .filterIsInstance<MarkdownBlock.Table>()
            .singleOrNull()
        assertNotNull("Expected a single parsed table block", table)
        assertEquals(listOf("Item\nName", "Notes", "Literal Tag"), table!!.header)
        assertEquals(2, table.rows.size)
        assertEquals(
            listOf("Alpha\nBeta", "One\nTwo\nThree", "Use `<br>` here"),
            table.rows[0],
        )
        assertEquals(
            listOf("Gamma\nDelta", "Plain cell", "``<br />`` and\nbreak"),
            table.rows[1],
        )
    }

    @Test
    fun normalizeLatexForMarkwon_normalizesBrOutsideCode() {
        val input = "Step 1<br />Step 2 with `<br>` and \$x + y\$"
        assertEquals(
            "Step 1\nStep 2 with `<br>` and \$\$x + y\$\$",
            normalizeLatexForMarkwon(input),
        )
    }
}
