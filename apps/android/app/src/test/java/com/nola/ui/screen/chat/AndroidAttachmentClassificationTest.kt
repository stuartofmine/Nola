package com.nola.ui.screen.chat

import java.io.ByteArrayOutputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidAttachmentClassificationTest {

    private fun buildZip(vararg entries: Pair<String, String>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zip ->
            entries.forEach { (name, content) ->
                zip.putNextEntry(ZipEntry(name))
                zip.write(content.toByteArray(Charsets.UTF_8))
                zip.closeEntry()
            }
        }
        return out.toByteArray()
    }

    @Test
    fun detectsPdfByExtensionMimeOrMagicBytes() {
        val pdfBytes = "%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".toByteArray(Charsets.US_ASCII)

        assertTrue(isPdfMagicBytes(pdfBytes))
        assertFalse(isPdfMagicBytes("plain text".toByteArray(Charsets.UTF_8)))

        assertEquals(
            AndroidDocumentKind.Pdf,
            classifyAndroidDocumentKind("report.pdf", "*/*", ByteArray(0)),
        )
        assertEquals(
            AndroidDocumentKind.Pdf,
            classifyAndroidDocumentKind("document:1000012345", "application/pdf", ByteArray(0)),
        )
        assertEquals(
            AndroidDocumentKind.Pdf,
            classifyAndroidDocumentKind("1000012345", "application/octet-stream", pdfBytes),
        )
    }

    @Test
    fun detectsDocxPptxXlsxAndTextWithoutExtension() {
        assertEquals(
            AndroidDocumentKind.Docx,
            classifyAndroidDocumentKind(
                "document:42",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                ByteArray(0),
            ),
        )
        assertEquals(
            AndroidDocumentKind.Pptx,
            classifyAndroidDocumentKind(
                "document:45",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                ByteArray(0),
            ),
        )
        assertEquals(
            AndroidDocumentKind.Xlsx,
            classifyAndroidDocumentKind(
                "document:46",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                ByteArray(0),
            ),
        )
        assertEquals(
            AndroidDocumentKind.PlainText,
            classifyAndroidDocumentKind("document:43", "text/plain; charset=utf-8", ByteArray(0)),
        )
        assertEquals(
            AndroidDocumentKind.PlainText,
            classifyAndroidDocumentKind("document:44", "application/json", ByteArray(0)),
        )
        assertEquals(
            AndroidDocumentKind.Unsupported,
            classifyAndroidDocumentKind("archive.bin", "application/octet-stream", byteArrayOf(0, 1, 2, 3)),
        )
    }

    @Test
    fun sniffsAndExtractsPptxAndXlsxLocally() {
        val pptxBytes = buildZip(
            "ppt/presentation.xml" to "<p:presentation/>",
            "ppt/slides/slide2.xml" to "<p:sld><a:p><a:t>Summary Slide</a:t></a:p></p:sld>",
            "ppt/slides/slide1.xml" to "<p:sld><a:p><a:t>Q4 汇报</a:t></a:p></p:sld>",
        )
        assertEquals(
            AndroidDocumentKind.Pptx,
            classifyAndroidDocumentKind("1000099", "application/octet-stream", pptxBytes),
        )
        val pptxText = extractPptxText(pptxBytes)
        assertTrue(pptxText.indexOf("[Slide 1]\nQ4 汇报") < pptxText.indexOf("[Slide 2]\nSummary Slide"))

        val xlsxBytes = buildZip(
            "xl/workbook.xml" to "<workbook/>",
            "xl/sharedStrings.xml" to "<sst><si><t>项目</t></si><si><t>Orion-2026</t></si></sst>",
            "xl/worksheets/sheet1.xml" to "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c><c t=\"s\"><v>1</v></c><c><v>428</v></c></row></sheetData></worksheet>",
        )
        assertEquals(
            AndroidDocumentKind.Xlsx,
            classifyAndroidDocumentKind("1000100", "application/octet-stream", xlsxBytes),
        )
        val xlsxText = extractXlsxText(xlsxBytes)
        assertTrue(xlsxText.contains("[Sheet 1]"))
        assertTrue(xlsxText.contains("项目 | Orion-2026 | 428"))
    }
}
