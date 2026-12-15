package com.nola.ui.components

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.webkit.JavascriptInterface
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.TextView
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.WrapText
import androidx.compose.material3.IconToggleButton
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.ui.platform.testTag
import com.nola.ui.screen.chat.MessageCopyAction
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import com.nola.data.local.CorePresentationPolicy
import com.nola.ui.screen.chat.isExternalAnswerSource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import com.nola.R
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import io.noties.markwon.Markwon
import io.noties.markwon.AbstractMarkwonPlugin
import io.noties.markwon.SoftBreakAddsNewLinePlugin
import io.noties.markwon.core.MarkwonTheme
import io.noties.markwon.ext.latex.JLatexAsyncDrawableSpan
import io.noties.markwon.ext.latex.JLatexMathPlugin
import io.noties.markwon.ext.strikethrough.StrikethroughPlugin
import io.noties.markwon.ext.tables.TablePlugin
import io.noties.markwon.ext.tables.TableTheme
import io.noties.markwon.inlineparser.MarkwonInlineParserPlugin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import com.nola.agent.trace.StreamingMarkdownProjectionCache

/**
 * Renders markdown text using Compose. Supports:
 * - Headings (# → ######) with sizing/weight
 * - Bold (**text** or __text__), italic (*text* or _text_), strikethrough (~~text~~)
 * - Inline code (`text`)
 * - Fenced code blocks (```...```) with copy button
 * - Unordered lists (- or * items)
 * - Ordered lists (1. items)
 * - Blockquotes (> text)
 * - Horizontal rules (---)
 * - Links [text](url)
 */
@Composable
fun MarkdownRenderer(
    text: String,
    modifier: Modifier = Modifier,
    enableMermaid: Boolean = true,
    revealAppendedText: Boolean = false,
    streamInProgress: Boolean = revealAppendedText,
    replyProse: Boolean = false,
) {
    val segments = remember(text, enableMermaid) {
        if (enableMermaid) splitMermaidSegments(text) else listOf(MarkdownSegment.Markdown(text))
    }
    if (segments.size == 1 && segments.first() is MarkdownSegment.Markdown) {
        MarkdownTextSegments(
            text = text,
            replyProse = replyProse,
            revealAppendedText = revealAppendedText,
            streamInProgress = streamInProgress,
            modifier = modifier,
        )
        return
    }

    Column(modifier = modifier.fillMaxWidth()) {
        segments.forEachIndexed { index, segment ->
            when (segment) {
                is MarkdownSegment.Markdown -> {
                    if (segment.text.isNotBlank()) {
                        MarkdownTextSegments(
                            text = segment.text,
                            replyProse = replyProse,
                            revealAppendedText = revealAppendedText,
                            streamInProgress = streamInProgress,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
                is MarkdownSegment.Mermaid -> {
                    MermaidDiagramView(source = segment.source, modifier = Modifier.fillMaxWidth())
                }
                is MarkdownSegment.Svg -> {
                    SafeSvgDiagramView(source = segment.source, modifier = Modifier.fillMaxWidth())
                }
            }
            if (index < segments.lastIndex) {
                Spacer(Modifier.height(8.dp))
            }
        }
    }
}

@Composable
private fun MarkdownTextSegments(
    text: String,
    replyProse: Boolean,
    modifier: Modifier,
    revealAppendedText: Boolean,
    streamInProgress: Boolean,
) {
    val cache = remember { StreamingMarkdownProjectionCache() }
    val segments = remember(text, streamInProgress) {
        val projection = cache.project(text, complete = !streamInProgress)
        val tail = projection.mutableTail
        val blocks = if (tail == null) projection.committedBlocks else
            projection.committedBlocks + tail.copy(markdown = stabilizeStreamingMarkdownTail(tail.markdown))
        if (blocks.size < 2) blocks else buildList {
            // Keep code and tables native, but let TextView select across prose.
            var index = 0
            while (index < blocks.size) {
                val first = blocks[index]
                val start = index
                while (index < blocks.size) {
                    val source = blocks[index].markdown.trimStart()
                    if (source.startsWith("```") || source.startsWith("~~~") ||
                        hasEstablishedMarkdownTable(source.lines())) break
                    index++
                }
                if (index == start) {
                    add(first)
                    index++
                } else {
                    add(first.copy(markdown = blocks.subList(start, index).joinToString("") { it.markdown }))
                }
            }
        }
    }
    // Always keep the same Column + key(segment.id) tree regardless of whether a
    // code block or table has appeared yet, so earlier prose blocks never unmount
    // and lose their measured height mid-stream.
    Column(
        modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        segments.forEach { segment ->
            key(segment.id) {
                val structured = remember(segment.markdown) {
                    val source = segment.markdown.trimStart()
                    if (source.startsWith("```") || source.startsWith("~~~") ||
                        hasEstablishedMarkdownTable(source.lines())) {
                        parseMarkdownBlocks(source).singleOrNull()
                    } else null
                }
                when (structured) {
                    is MarkdownBlock.CodeBlock -> MarkdownCodeBlock(structured)
                    is MarkdownBlock.Table -> MarkdownTable(structured)
                    else -> RichMarkdownRenderer(
                        text = segment.markdown,
                        textStyle = if (replyProse) MaterialTheme.typography.bodyLarge.copy(
                            fontFamily = FontFamily.Serif, fontSize = 17.sp, lineHeight = 27.sp,
                        ) else MaterialTheme.typography.bodyLarge,
                        revealAppendedText = revealAppendedText,
                        streamInProgress = streamInProgress,
                        modifier = Modifier.fillMaxWidth().clearAndSetSemantics {
                            this.text = AnnotatedString(segment.markdown)
                        },
                    )
                }
            }
        }
    }
}

private sealed class MarkdownSegment {
    data class Markdown(val text: String) : MarkdownSegment()
    data class Mermaid(val source: String) : MarkdownSegment()
    data class Svg(val source: String) : MarkdownSegment()
}

private fun splitMermaidSegments(markdown: String): List<MarkdownSegment> {
    val lines = markdown.split('\n')
    val segments = mutableListOf<MarkdownSegment>()
    val markdownBuffer = mutableListOf<String>()
    val diagramBuffer = mutableListOf<String>()
    var activeFenceKind: String? = null // "mermaid" or "svg"
    var fenceMarker = ""
    var fenceOpeningLine = ""

    fun flushMarkdown() {
        val text = markdownBuffer.joinToString("\n")
        if (text.isNotBlank()) segments.add(MarkdownSegment.Markdown(text))
        markdownBuffer.clear()
    }

    fun flushDiagram() {
        val content = diagramBuffer.joinToString("\n").trim('\n')
        when (activeFenceKind) {
            "mermaid" -> segments.add(MarkdownSegment.Mermaid(content))
            "svg" -> segments.add(MarkdownSegment.Svg(content))
        }
        diagramBuffer.clear()
    }

    for (line in lines) {
        val trimmed = line.trim()
        if (activeFenceKind != null) {
            if (trimmed.startsWith(fenceMarker)) {
                flushDiagram()
                activeFenceKind = null
                fenceMarker = ""
                fenceOpeningLine = ""
            } else {
                diagramBuffer.add(line)
            }
            continue
        }

        val marker = when {
            trimmed.startsWith("```") -> "```"
            trimmed.startsWith("~~~") -> "~~~"
            else -> ""
        }
        val language = if (marker.isNotEmpty()) {
            trimmed.removePrefix(marker).trim().split(Regex("\\s+")).firstOrNull().orEmpty()
        } else {
            ""
        }
        if (marker.isNotEmpty() && (language.equals("mermaid", ignoreCase = true) || language.equals("svg", ignoreCase = true))) {
            flushMarkdown()
            activeFenceKind = language.lowercase()
            fenceMarker = marker
            fenceOpeningLine = line
            diagramBuffer.clear()
        } else {
            markdownBuffer.add(line)
        }
    }

    if (activeFenceKind != null) {
        segments.add(MarkdownSegment.Markdown((listOf(fenceOpeningLine) + diagramBuffer).joinToString("\n")))
    }
    flushMarkdown()
    return segments.ifEmpty { listOf(MarkdownSegment.Markdown(markdown)) }
}

@SuppressLint("SetJavaScriptEnabled")
@Suppress("DEPRECATION")
@Composable
private fun MermaidDiagramView(
    source: String,
    modifier: Modifier = Modifier
) {
    val isDarkMode = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val mermaidTheme = if (isDarkMode) "dark" else "default"
    val textColor = "#%06X".format(MaterialTheme.colorScheme.onSurface.toArgb() and 0xFFFFFF)
    val loadKey = "$mermaidTheme\n$source"

    key(loadKey) {
        var diagramHeight by remember { mutableStateOf(240.dp) }
        var lastHeightDp by remember { mutableStateOf(0) }
        var zoom by remember { mutableStateOf(1.0f) }
        var isExpanded by remember { mutableStateOf(false) }
        var copied by remember { mutableStateOf(false) }
        var webViewRef by remember { mutableStateOf<WebView?>(null) }
        val clipboard = LocalClipboardManager.current
        val copyLabel = stringResource(com.nola.R.string.chat_message_action_copy)
        val copiedLabel = stringResource(com.nola.R.string.chat_message_copied)
        val shape = RoundedCornerShape(NolaRadius.md)

        LaunchedEffect(copied) {
            if (copied) {
                kotlinx.coroutines.delay(1500)
                copied = false
            }
        }

        LaunchedEffect(zoom) {
            webViewRef?.evaluateJavascript("window.__setZoom && window.__setZoom($zoom);", null)
        }

        Column(
            modifier = modifier
                .fillMaxWidth()
                .clip(shape)
                .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.035f))
                .border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.22f), shape)
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                    .padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(
                    text = "Mermaid",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable { zoom = (zoom - 0.2f).coerceAtLeast(0.6f) }
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    ) {
                        Text("−", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable { zoom = 1.0f }
                            .padding(horizontal = 6.dp, vertical = 4.dp)
                    ) {
                        Text("${(zoom * 100).toInt()}%", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable { zoom = (zoom + 0.2f).coerceAtMost(2.4f) }
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    ) {
                        Text("+", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable {
                                clipboard.setText(androidx.compose.ui.text.AnnotatedString(source))
                                copied = true
                            }
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    ) {
                        Text(
                            if (copied) copiedLabel else copyLabel,
                            style = MaterialTheme.typography.labelSmall,
                            color = if (copied) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable { isExpanded = true }
                            .padding(horizontal = 8.dp, vertical = 4.dp)
                    ) {
                        Text("⤢", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }

            AndroidView(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(diagramHeight)
                    .heightIn(min = 200.dp, max = 560.dp),
                factory = { context ->
                    WebView(context).apply {
                        setBackgroundColor(android.graphics.Color.TRANSPARENT)
                        webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(
                                view: WebView?,
                                request: android.webkit.WebResourceRequest?
                            ): Boolean = true

                            @Deprecated("Deprecated in Java")
                            override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean = true
                        }
                        isVerticalScrollBarEnabled = true
                        isHorizontalScrollBarEnabled = true
                        overScrollMode = WebView.OVER_SCROLL_NEVER
                        settings.javaScriptEnabled = true
                        settings.domStorageEnabled = false
                        settings.cacheMode = WebSettings.LOAD_DEFAULT
                        settings.allowFileAccess = false
                        settings.allowContentAccess = false
                        settings.allowFileAccessFromFileURLs = false
                        settings.allowUniversalAccessFromFileURLs = false
                        settings.loadWithOverviewMode = false
                        settings.useWideViewPort = true
                        addJavascriptInterface(MermaidHeightBridge { heightDp ->
                            val boundedDp = heightDp.coerceIn(200, 560)
                            if (lastHeightDp == 0 || abs(boundedDp - lastHeightDp) >= 4) {
                                lastHeightDp = boundedDp
                                diagramHeight = boundedDp.dp.coerceIn(200.dp, 560.dp)
                            }
                        }, "NolaMermaid")
                        webViewRef = this
                    }
                },
                onRelease = { webView ->
                    webViewRef = null
                    webView.removeJavascriptInterface("NolaMermaid")
                    webView.stopLoading()
                    webView.destroy()
                },
                update = { webView ->
                    webViewRef = webView
                    if (webView.tag == loadKey) return@AndroidView
                    webView.tag = loadKey
                    webView.loadDataWithBaseURL(
                        "file:///android_asset/vendor/mermaid/",
                        mermaidHtml(source, mermaidTheme, textColor, interactiveViewport = false),
                        "text/html",
                        "UTF-8",
                        null
                    )
                }
            )
        }

        if (isExpanded) {
            Dialog(
                onDismissRequest = { isExpanded = false },
                properties = DialogProperties(usePlatformDefaultWidth = false)
            ) {
                var modalZoom by remember { mutableStateOf(1.0f) }
                var modalWebView by remember { mutableStateOf<WebView?>(null) }
                LaunchedEffect(modalZoom) {
                    modalWebView?.evaluateJavascript("window.__setZoom && window.__setZoom($modalZoom);", null)
                }
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(MaterialTheme.colorScheme.surface)
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f))
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text("Mermaid", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable { modalZoom = (modalZoom - 0.2f).coerceAtLeast(0.6f) }
                                    .padding(horizontal = 10.dp, vertical = 6.dp)
                            ) {
                                Text("−", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable { modalZoom = 1.0f }
                                    .padding(horizontal = 8.dp, vertical = 6.dp)
                            ) {
                                Text("${(modalZoom * 100).toInt()}%", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurface)
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable { modalZoom = (modalZoom + 0.2f).coerceAtMost(2.6f) }
                                    .padding(horizontal = 10.dp, vertical = 6.dp)
                            ) {
                                Text("+", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable {
                                        clipboard.setText(androidx.compose.ui.text.AnnotatedString(source))
                                        copied = true
                                    }
                                    .padding(horizontal = 10.dp, vertical = 6.dp)
                            ) {
                                Text(
                                    if (copied) copiedLabel else copyLabel,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = if (copied) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
                                )
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable { isExpanded = false }
                                    .padding(horizontal = 10.dp, vertical = 6.dp)
                            ) {
                                Text("✕", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
                            }
                        }
                    }
                    AndroidView(
                        modifier = Modifier.fillMaxSize(),
                        factory = { context ->
                            WebView(context).apply {
                                setBackgroundColor(android.graphics.Color.TRANSPARENT)
                                webViewClient = object : WebViewClient() {
                                    override fun shouldOverrideUrlLoading(
                                        view: WebView?,
                                        request: android.webkit.WebResourceRequest?
                                    ): Boolean = true

                                    @Deprecated("Deprecated in Java")
                                    override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean = true
                                }
                                settings.javaScriptEnabled = true
                                settings.domStorageEnabled = false
                                settings.allowFileAccess = false
                                settings.allowContentAccess = false
                                settings.allowFileAccessFromFileURLs = false
                                settings.allowUniversalAccessFromFileURLs = false
                                settings.useWideViewPort = true
                                settings.builtInZoomControls = true
                                settings.displayZoomControls = false
                                modalWebView = this
                                loadDataWithBaseURL(
                                    "file:///android_asset/vendor/mermaid/",
                                    mermaidHtml(source, mermaidTheme, textColor, interactiveViewport = true),
                                    "text/html",
                                    "UTF-8",
                                    null
                                )
                            }
                        },
                        onRelease = { webView ->
                            modalWebView = null
                            webView.stopLoading()
                            webView.destroy()
                        }
                    )
                }
            }
        }
    }
}

private class MermaidHeightBridge(
    private val onHeight: (Int) -> Unit
) {
    private val mainHandler = Handler(Looper.getMainLooper())

    @JavascriptInterface
    fun postHeight(height: Int) {
        mainHandler.post {
            onHeight(height)
        }
    }
}

private fun stripMermaidHardcodedStyles(source: String): String =
    source.lines()
        .filterNot { Regex("""^\s*(classDef|style|linkStyle|class)\s+""", RegexOption.IGNORE_CASE).containsMatchIn(it) }
        .joinToString("\n")
        .trim()

private fun mermaidHtml(source: String, theme: String, textColor: String, interactiveViewport: Boolean = false): String {
    val dark = theme == "dark"
    val cleanedSource = stripMermaidHardcodedStyles(source)
    val escaped = escapeHtml(cleanedSource)
    val jsSource = jsString(cleanedSource)
    val bg = if (dark) "#0b0f17" else "#fafcff"
    val dot = if (dark) "rgba(148,163,184,0.14)" else "rgba(15,23,42,0.08)"
    val fg = if (dark) "#f1f5f9" else "#0f172a"
    val nodeShadow = if (dark) {
        "drop-shadow(0 4px 12px rgba(2,6,23,0.55)) drop-shadow(0 0 1px rgba(56,189,248,0.28))"
    } else {
        "drop-shadow(0 3px 10px rgba(15,23,42,0.08))"
    }
    val viewportMeta = if (interactiveViewport) {
        "width=device-width, initial-scale=1.0, minimum-scale=0.4, maximum-scale=4.0, user-scalable=yes"
    } else {
        "width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no"
    }
    val themeVars = if (dark) {
        """{"darkMode":true,"background":"transparent","fontFamily":"-apple-system,Roboto,sans-serif","fontSize":"13.5px","primaryColor":"#151c2c","primaryTextColor":"#f1f5f9","primaryBorderColor":"#38bdf8","secondaryColor":"#131926","secondaryTextColor":"#e2e8f0","secondaryBorderColor":"#6366f1","tertiaryColor":"#111622","tertiaryTextColor":"#cbd5e1","tertiaryBorderColor":"#334155","lineColor":"#38bdf8","textColor":"#e2e8f0","mainBkg":"#151c2c","nodeBorder":"#38bdf8","clusterBkg":"#0f1420","clusterBorder":"#334155","edgeLabelBackground":"#0d111a","actorBkg":"#151c2c","actorBorder":"#38bdf8","actorTextColor":"#f1f5f9","signalColor":"#7dd3fc","signalTextColor":"#e2e8f0"}"""
    } else {
        """{"darkMode":false,"background":"transparent","fontFamily":"-apple-system,Roboto,sans-serif","fontSize":"13.5px","primaryColor":"#f0f7ff","primaryTextColor":"#0f172a","primaryBorderColor":"#0284c7","secondaryColor":"#f5f3ff","secondaryTextColor":"#1e1b4b","secondaryBorderColor":"#6366f1","tertiaryColor":"#f8fafc","tertiaryTextColor":"#334155","tertiaryBorderColor":"#cbd5e1","lineColor":"#0284c7","textColor":"#0f172a","mainBkg":"#f0f7ff","nodeBorder":"#0284c7","clusterBkg":"#f8fafc","clusterBorder":"#cbd5e1","edgeLabelBackground":"#ffffff","actorBkg":"#f0f7ff","actorBorder":"#0284c7","actorTextColor":"#0f172a","signalColor":"#0369a1","signalTextColor":"#0f172a"}"""
    }
    return """
        <!doctype html>
        <html>
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="$viewportMeta">
        <style>
        html, body { margin: 0; padding: 0; width: 100%; min-height: 100%; background-color: $bg; background-image: radial-gradient($dot 1px, transparent 1px); background-size: 18px 18px; color: $fg; font-family: Roboto, sans-serif; overflow: auto; }
        #stage { box-sizing: border-box; min-width: 100%; padding: 14px; display: flex; justify-content: center; align-items: flex-start; }
        .mermaid { display: inline-block; line-height: 0; }
        .fallback { white-space: pre; font-family: monospace; font-size: 13px; color: $textColor; }
        .mermaid svg { display: block; max-width: none !important; overflow: visible; }
        .node rect, .node polygon, .node path { rx: 10px; ry: 10px; stroke-width: 1.45px; filter: $nodeShadow; }
        .cluster rect { rx: 14px; ry: 14px; stroke-width: 1.15px; stroke-dasharray: 5 4; }
        .edgePath path.path, .flowchart-link { stroke-width: 1.65px; stroke-linecap: round; }
        .edgeLabel { font-size: 12px; font-weight: 500; }
        </style>
        <script src="mermaid.min.js"></script>
        </head>
        <body>
        <div id="stage"><div class="mermaid">$escaped</div></div>
        <script>
        let intrinsicW = 0, intrinsicH = 0, currentZoom = 1.0;
        function postHeight(hVal) {
          const h = Math.max(180, Math.ceil(hVal || document.documentElement.scrollHeight || document.body.scrollHeight || 220));
          if (window.NolaMermaid) {
            window.NolaMermaid.postHeight(h);
          }
        }
        function applyLayout(z) {
          currentZoom = Math.max(0.5, Math.min(3.0, Number(z) || 1.0));
          const svg = document.querySelector('.mermaid svg');
          if (!svg || intrinsicW <= 0 || intrinsicH <= 0) { postHeight(); return; }
          const viewportW = Math.max(240, (window.innerWidth || document.documentElement.clientWidth || 340) - 28);
          const baseScale = Math.min(1.0, viewportW / intrinsicW);
          const w = Math.max(120, Math.round(intrinsicW * baseScale * currentZoom));
          const h = Math.max(100, Math.round(intrinsicH * baseScale * currentZoom));
          svg.setAttribute('width', String(w));
          svg.setAttribute('height', String(h));
          svg.style.width = w + 'px';
          svg.style.height = h + 'px';
          svg.style.maxWidth = 'none';
          document.getElementById('stage').style.justifyContent = w <= viewportW ? 'center' : 'flex-start';
          postHeight(h + 28);
        }
        window.__setZoom = function(z) { applyLayout(z); };
        window.addEventListener('resize', () => applyLayout(currentZoom));
        function showFallback() {
          document.getElementById('stage').innerHTML = '<pre class="fallback"></pre>';
          document.querySelector('.fallback').textContent = $jsSource;
          postHeight();
        }
        if (window.mermaid) {
          try {
            const diagram = document.querySelector('.mermaid');
            if (!diagram) {
              showFallback();
            } else {
              mermaid.initialize({
                startOnLoad: false,
                securityLevel: 'strict',
                look: 'neo',
                theme: 'base',
                themeVariables: $themeVars,
                flowchart: { htmlLabels: false, curve: 'basis', nodeSpacing: 40, rankSpacing: 48, padding: 14, useMaxWidth: false },
                sequence: { useMaxWidth: false, actorMargin: 44, boxMargin: 10, mirrorActors: false }
              });
              Promise.resolve(mermaid.run({ nodes: [diagram] })).then(() => {
                const svg = diagram.querySelector('svg');
                if (svg) {
                  const vb = svg.viewBox && svg.viewBox.baseVal;
                  if (vb && vb.width > 0 && vb.height > 0) {
                    intrinsicW = vb.width;
                    intrinsicH = vb.height;
                  } else {
                    const r = svg.getBoundingClientRect();
                    intrinsicW = r.width || 480;
                    intrinsicH = r.height || 260;
                    svg.setAttribute('viewBox', '0 0 ' + intrinsicW + ' ' + intrinsicH);
                  }
                  svg.removeAttribute('style');
                }
                requestAnimationFrame(() => applyLayout(currentZoom));
              }).catch(showFallback);
            }
          } catch (error) {
            showFallback();
          }
        } else {
          showFallback();
        }
        window.addEventListener('load', () => applyLayout(currentZoom));
        setTimeout(() => applyLayout(currentZoom), 350);
        </script>
        </body>
        </html>
    """.trimIndent()
}

internal data class SanitizedSvg(val svg: String, val width: Int, val height: Int)

private val SVG_FORBIDDEN_ELEMENTS = Regex(
    """<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*>[\s\S]*?<\s*/\s*\1\s*>|<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*/?>""",
    setOf(RegexOption.IGNORE_CASE)
)
private val SVG_EVENT_HANDLERS = Regex("""\s+on[a-z0-9_-]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)""", RegexOption.IGNORE_CASE)
private val SVG_DANGEROUS_HREF = Regex("""\s+(?:xlink:)?(?:href|src|action|formaction)\s*=\s*(?:"\s*(?:javascript:|vbscript:|data:|https?:|//)[^"]*"|'\s*(?:javascript:|vbscript:|data:|https?:|//)[^']*'|[^\s>]*?(?:javascript:|vbscript:|data:|https?:|//)[^\s>]*)""", RegexOption.IGNORE_CASE)
private val SVG_EXTERNAL_CSS_URL = Regex("""url\(\s*['"]?\s*(?!#)[^)]+\)""", RegexOption.IGNORE_CASE)
private val SVG_CSS_IMPORT = Regex("""@import\b[^;]*;?""", RegexOption.IGNORE_CASE)
private val SVG_VIEWBOX = Regex("""\bviewBox\s*=\s*["']\s*([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)\s*["']""", RegexOption.IGNORE_CASE)
private val SVG_WIDTH_ATTR = Regex("""\bwidth\s*=\s*["']\s*([\d.]+)""", RegexOption.IGNORE_CASE)
private val SVG_HEIGHT_ATTR = Regex("""\bheight\s*=\s*["']\s*([\d.]+)""", RegexOption.IGNORE_CASE)

internal fun sanitizeInlineSvg(raw: String): SanitizedSvg? {
    if (raw.isEmpty() || raw.length > 512_000) return null
    val cleaned0 = raw
        .replace(Regex("""<\?xml[\s\S]*?\?>""", RegexOption.IGNORE_CASE), "")
        .replace(Regex("""<!DOCTYPE[\s\S]*?>""", RegexOption.IGNORE_CASE), "")
        .replace(Regex("""<!--[\s\S]*?-->"""), "")
        .trim()
    val startMatch = Regex("""<svg\b""", RegexOption.IGNORE_CASE).find(cleaned0) ?: return null
    val endMatch = Regex("""</svg\s*>""", RegexOption.IGNORE_CASE).find(cleaned0, startMatch.range.first) ?: return null
    var svg = cleaned0.substring(startMatch.range.first, endMatch.range.last + 1)

    repeat(4) {
        val next = SVG_FORBIDDEN_ELEMENTS.replace(svg, "")
        if (next == svg) return@repeat
        svg = next
    }
    svg = SVG_EVENT_HANDLERS.replace(svg, "")
    svg = SVG_DANGEROUS_HREF.replace(svg, "")
    svg = SVG_CSS_IMPORT.replace(svg, "")
    svg = SVG_EXTERNAL_CSS_URL.replace(svg, "none")

    val openEnd = svg.indexOf('>')
    if (openEnd > 0 && !svg.substring(0, openEnd).contains("xmlns", ignoreCase = true)) {
        svg = svg.replaceFirst(Regex("""<svg\b""", RegexOption.IGNORE_CASE), """<svg xmlns="http://www.w3.org/2000/svg"""")
    }

    val openTag = if (openEnd > 0) svg.substring(0, svg.indexOf('>') + 1) else svg
    val vb = SVG_VIEWBOX.find(openTag)
    val width = (vb?.groupValues?.getOrNull(3)?.toDoubleOrNull()
        ?: SVG_WIDTH_ATTR.find(openTag)?.groupValues?.getOrNull(1)?.toDoubleOrNull()
        ?: 720.0).toInt().coerceIn(240, 2400)
    val height = (vb?.groupValues?.getOrNull(4)?.toDoubleOrNull()
        ?: SVG_HEIGHT_ATTR.find(openTag)?.groupValues?.getOrNull(1)?.toDoubleOrNull()
        ?: 420.0).toInt().coerceIn(160, 1800)

    return SanitizedSvg(svg = svg, width = width, height = height)
}

@Suppress("DEPRECATION")
@Composable
private fun SafeSvgDiagramView(
    source: String,
    modifier: Modifier = Modifier
) {
    val sanitized = remember(source) { sanitizeInlineSvg(source) }
    if (sanitized == null) {
        MarkdownCodeBlock(MarkdownBlock.CodeBlock(language = "svg", code = source))
        return
    }
    val systemDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    var backdropOverride by remember(source) { mutableStateOf<Boolean?>(null) }
    val dark = backdropOverride ?: systemDark
    val bg = if (dark) "#0b0f17" else "#fafcff"
    val dot = if (dark) "rgba(148,163,184,0.14)" else "rgba(15,23,42,0.08)"
    val fg = if (dark) "#f1f5f9" else "#0f172a"
    val html = remember(sanitized.svg, dark) {
        """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        html, body { margin: 0; padding: 0; width: 100%; min-height: 100%; background-color: $bg; background-image: radial-gradient($dot 1px, transparent 1px); background-size: 18px 18px; color: $fg; display: flex; align-items: center; justify-content: center; }
        .stage { padding: 14px; box-sizing: border-box; width: 100%; display: flex; align-items: center; justify-content: center; }
        svg { max-width: 100%; height: auto; display: block; }
        a { pointer-events: none; }
        </style></head><body><div class="stage">${sanitized.svg}</div></body></html>
        """.trimIndent()
    }
    val boundedHeight = sanitized.height.coerceIn(180, 520).dp
    val shape = RoundedCornerShape(NolaRadius.md)
    val loadKey = "$dark\n${sanitized.svg}"

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.03f))
            .border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.22f), shape)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                .padding(horizontal = 12.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(
                text = "SVG",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Box(
                modifier = Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable { backdropOverride = !dark }
                    .padding(horizontal = 8.dp, vertical = 4.dp)
            ) {
                Text(
                    text = if (dark) "☀" else "☾",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        }
        AndroidView(
            modifier = Modifier
                .fillMaxWidth()
                .height(boundedHeight),
            factory = { context ->
                WebView(context).apply {
                    setBackgroundColor(android.graphics.Color.TRANSPARENT)
                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView?,
                            request: android.webkit.WebResourceRequest?
                        ): Boolean = true

                        @Deprecated("Deprecated in Java")
                        override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean = true
                    }
                    settings.javaScriptEnabled = false
                    settings.domStorageEnabled = false
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    settings.allowFileAccessFromFileURLs = false
                    settings.allowUniversalAccessFromFileURLs = false
                    settings.builtInZoomControls = true
                    settings.displayZoomControls = false
                }
            },
            onRelease = { webView ->
                webView.stopLoading()
                webView.destroy()
            },
            update = { webView ->
                if (webView.tag == loadKey) return@AndroidView
                webView.tag = loadKey
                webView.loadDataWithBaseURL(null, html, "text/html", "UTF-8", null)
            }
        )
    }
}

private fun escapeHtml(value: String): String =
    value.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")

private fun jsString(value: String): String =
    "\"" + value
        .replace("\\", "\\\\")
        .replace("\"", "\\\"")
        .replace("<", "\\u003c")
        .replace(">", "\\u003e")
        .replace("/", "\\/")
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\u2028", "\\u2028")
        .replace("\u2029", "\\u2029") + "\""

// Align the formula with the text run, excluding paragraph line spacing.
private class FormulaSpan(
    theme: MarkwonTheme,
    private val source: JLatexAsyncDrawableSpan,
    private val streaming: Boolean,
) :
    io.noties.markwon.image.AsyncDrawableSpan(theme, source.drawable, ALIGN_CENTER, false) {
    val block = source.javaClass == JLatexAsyncDrawableSpan::class.java

    override fun getSize(paint: android.graphics.Paint, text: CharSequence, start: Int, end: Int,
                         fm: android.graphics.Paint.FontMetricsInt?): Int {
        if (streaming && !drawable.hasResult()) {
            if (fm != null) paint.getFontMetricsInt(fm)
            return paint.measureText("…").roundToInt()
        }
        if (block) return source.getSize(paint, text, start, end, fm)
        val width = source.getSize(paint, text, start, end, null)
        if (fm != null) {
            paint.getFontMetricsInt(fm)
            val center = (fm.ascent + fm.descent) / 2
            val height = drawable.bounds.height()
            fm.ascent = minOf(fm.ascent, center - height / 2)
            fm.descent = maxOf(fm.descent, center + (height + 1) / 2)
            fm.top = minOf(fm.top, fm.ascent)
            fm.bottom = maxOf(fm.bottom, fm.descent)
        }
        return width
    }

    override fun draw(canvas: android.graphics.Canvas, text: CharSequence, start: Int, end: Int,
                      x: Float, top: Int, y: Int, bottom: Int, paint: android.graphics.Paint) {
        if (streaming && !drawable.hasResult()) {
            drawable.initWithKnownDimensions(io.noties.markwon.utils.SpanUtils.width(canvas, text), paint.textSize)
            if (!drawable.hasResult()) {
                canvas.drawText("…", x, y.toFloat(), paint)
                return
            }
        }
        val offset = if (block) 0 else y + ((paint.ascent() + paint.descent()) / 2).toInt() - (top + bottom) / 2
        source.draw(canvas, text, start, end, x, top + offset, y, bottom + offset, paint)
    }
}

private data class MarkwonThemeKey(
    val bodyTextSizePx: Float,
    val density: Float,
    val textColor: Int,
    val linkColor: Int,
    val secondaryTextColor: Int,
    val outlineColor: Int,
    val codeBackgroundColor: Int,
    val tableOddRowColor: Int,
    val tableEvenRowColor: Int,
    val tableHeaderColor: Int,
)

internal fun isSafeHttpLinkDestination(destination: String): Boolean = isExternalAnswerSource(destination)

private fun referenceLabel(label: String, destination: String): String {
    if (label.trim().lowercase() !in CorePresentationPolicy.genericLinkLabels ||
        !isExternalAnswerSource(destination)) return label
    return "$label (${java.net.URI(destination).host})"
}

/**
 * Process-scoped cache of [Markwon] pipelines keyed by `applicationContext` and
 * theme colors so `LazyColumn` blocks and table cells share one pipeline instead
 * of rebuilding CommonMark/Markwon plugins on every composable block.
 */
private object MarkwonCache {
    private const val MAX_THEME_ENTRIES_PER_CONTEXT = 8
    private val lock = Any()
    private val byContext = java.util.WeakHashMap<Context, java.util.LinkedHashMap<MarkwonThemeKey, Markwon>>()

    fun getOrCreate(context: Context, key: MarkwonThemeKey): Markwon {
        val appContext = context.applicationContext ?: context
        synchronized(lock) {
            byContext[appContext]?.get(key)?.let { return it }
        }
        val built = buildMarkwon(appContext, key)
        synchronized(lock) {
            val themeMap = byContext.getOrPut(appContext) {
                object : java.util.LinkedHashMap<MarkwonThemeKey, Markwon>(4, 0.75f, true) {
                    override fun removeEldestEntry(
                        eldest: MutableMap.MutableEntry<MarkwonThemeKey, Markwon>?,
                    ): Boolean = size > MAX_THEME_ENTRIES_PER_CONTEXT
                }
            }
            return themeMap.getOrPut(key) { built }
        }
    }

    private fun buildMarkwon(context: Context, key: MarkwonThemeKey): Markwon {
        val tableTheme = TableTheme.Builder()
            .tableCellPadding((8f * key.density).toInt())
            .tableBorderColor(key.outlineColor)
            .tableBorderWidth(max(1, key.density.toInt()))
            .tableOddRowBackgroundColor(key.tableOddRowColor)
            .tableEvenRowBackgroundColor(key.tableEvenRowColor)
            .tableHeaderRowBackgroundColor(key.tableHeaderColor)
            .build()
        return Markwon.builder(context)
            .usePlugin(SoftBreakAddsNewLinePlugin.create())
            .usePlugin(object : AbstractMarkwonPlugin() {
                override fun beforeRender(node: org.commonmark.node.Node) {
                    node.accept(object : org.commonmark.node.AbstractVisitor() {
                        override fun visit(link: org.commonmark.node.Link) {
                            val label = link.firstChild as? org.commonmark.node.Text ?: return
                            if (label.next == null) label.literal = referenceLabel(label.literal, link.destination)
                        }
                    })
                }
                override fun configureConfiguration(builder: io.noties.markwon.MarkwonConfiguration.Builder) {
                    builder.linkResolver { view, link ->
                        val viewContext = view.context
                        if (!isSafeHttpLinkDestination(link)) {
                            android.widget.Toast.makeText(
                                viewContext,
                                viewContext.getString(R.string.common_open_link_failed),
                                android.widget.Toast.LENGTH_SHORT,
                            ).show()
                            return@linkResolver
                        }
                        runCatching {
                            val intent = android.content.Intent(
                                android.content.Intent.ACTION_VIEW,
                                android.net.Uri.parse(link),
                            ).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
                            viewContext.startActivity(intent)
                        }.onFailure {
                            android.widget.Toast.makeText(
                                viewContext,
                                viewContext.getString(R.string.common_open_link_failed),
                                android.widget.Toast.LENGTH_SHORT,
                            ).show()
                        }
                    }
                }
                override fun configureSpansFactory(builder: io.noties.markwon.MarkwonSpansFactory.Builder) {
                    builder.setFactory(org.commonmark.node.Link::class.java) { configuration, props ->
                        val destination = io.noties.markwon.core.CoreProps.LINK_DESTINATION.require(props)
                        if (!isSafeHttpLinkDestination(destination)) return@setFactory null
                        arrayOf(
                            object : io.noties.markwon.core.spans.LinkSpan(configuration.theme(), destination, configuration.linkResolver()) {
                                override fun updateDrawState(paint: android.text.TextPaint) {
                                    super.updateDrawState(paint)
                                    paint.color = key.linkColor
                                    paint.isUnderlineText = true
                                    paint.isFakeBoldText = false
                                }
                            }
                        )
                    }
                }
                override fun configureTheme(builder: MarkwonTheme.Builder) {
                    builder
                        .linkColor(key.linkColor)
                        .blockQuoteColor(key.secondaryTextColor)
                        .listItemColor(key.secondaryTextColor)
                        .codeTextColor(key.textColor)
                        .codeBlockTextColor(key.textColor)
                        .codeBackgroundColor(key.codeBackgroundColor)
                        .codeBlockBackgroundColor(key.codeBackgroundColor)
                        .headingBreakHeight(0)
                        .headingBreakColor(key.outlineColor)
                        .headingTextSizeMultipliers(
                            floatArrayOf(1.55f, 1.38f, 1.24f, 1.14f, 1.08f, 1.04f)
                        )
                        .thematicBreakColor(key.outlineColor)
                }
            })
            .usePlugin(TablePlugin.create(tableTheme))
            .usePlugin(StrikethroughPlugin.create())
            .usePlugin(MarkwonInlineParserPlugin.create())
            .usePlugin(JLatexMathPlugin.create(key.bodyTextSizePx) { builder ->
                builder.theme().textColor(key.textColor)
                builder.inlinesEnabled(true)
            })
            .build()
    }
}

private data class FormulaPreview(val drawable: android.graphics.drawable.Drawable, val latex: String)

// Enlarge the resolved vector directly. Keep the message's fitted bounds and
// callbacks intact, and avoid allocating a bitmap proportional to TeX length.
@Composable
private fun FormulaViewer(preview: FormulaPreview, dismiss: () -> Unit) {
    val formula = preview.drawable
    val density = LocalDensity.current
    val horizontal = rememberScrollState()
    Dialog(onDismissRequest = dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.padding(16.dp).fillMaxWidth()
                .background(MaterialTheme.colorScheme.surfaceContainerHigh, RoundedCornerShape(24.dp))
                .padding(12.dp),
        ) {
            IconButton(onClick = dismiss, modifier = Modifier.align(Alignment.End)) {
                Icon(Icons.Default.Close, stringResource(R.string.common_close))
            }
            Box(
                modifier = Modifier.weight(1f, fill = false).fillMaxWidth()
                    .verticalScroll(rememberScrollState()).horizontalScroll(horizontal)
                    .padding(horizontal = 8.dp, vertical = 20.dp),
                contentAlignment = Alignment.Center,
            ) {
                // Bound both axes for Compose's packed constraints without distorting tall matrices.
                val bounds = formula.bounds
                val scale = minOf(
                    formula.intrinsicWidth * 1.25f / bounds.width(),
                    16000f / maxOf(bounds.width(), bounds.height()),
                )
                Canvas(
                    modifier = with(density) { Modifier.size((bounds.width() * scale).toDp(), (bounds.height() * scale).toDp()) },
                    contentDescription = preview.latex,
                ) {
                    val canvas = drawContext.canvas.nativeCanvas
                    val saved = canvas.save()
                    try {
                        canvas.scale(size.width / formula.bounds.width(), size.height / formula.bounds.height())
                        canvas.translate(-formula.bounds.left.toFloat(), -formula.bounds.top.toFloat())
                        formula.draw(canvas)
                    } finally {
                        canvas.restoreToCount(saved)
                    }
                }
            }
            if (horizontal.maxValue in 1 until Int.MAX_VALUE) {
                val color = MaterialTheme.colorScheme.onSurfaceVariant
                Canvas(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp).height(2.dp)) {
                    val thumb = maxOf(16.dp.toPx(), size.width * size.width / (size.width + horizontal.maxValue))
                    val x = (size.width - thumb) * horizontal.value / horizontal.maxValue
                    drawRect(color.copy(alpha = .12f))
                    drawRect(color.copy(alpha = .55f), androidx.compose.ui.geometry.Offset(x, 0f),
                        androidx.compose.ui.geometry.Size(thumb, size.height))
                }
            }
        }
    }
}

@Composable
private fun RichMarkdownRenderer(
    text: String,
    modifier: Modifier = Modifier,
    revealAppendedText: Boolean = false,
    streamInProgress: Boolean = revealAppendedText,
    textStyle: androidx.compose.ui.text.TextStyle = MaterialTheme.typography.bodyLarge,
) {
    val context = LocalContext.current
    val textColor = MaterialTheme.colorScheme.onSurface.toArgb()
    val linkColor = MaterialTheme.colorScheme.primary.toArgb()
    val secondaryTextColor = MaterialTheme.colorScheme.onSurfaceVariant.toArgb()
    val outlineColor = MaterialTheme.colorScheme.outline.copy(alpha = 0.62f).toArgb()
    val codeBackgroundColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.48f).toArgb()
    val tableOddRowColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.12f).toArgb()
    val tableEvenRowColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.04f).toArgb()
    val tableHeaderColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.10f).toArgb()
    val density = LocalDensity.current
    var measuredContentHeightPx by remember { mutableIntStateOf(0) }
    var enlarged by remember(textColor, density, text) { mutableStateOf<FormulaPreview?>(null) }
    enlarged?.let { FormulaViewer(it) { enlarged = null } }
    val normalizedText = remember(text, streamInProgress) {
        normalizeLatexForMarkwon(text, streaming = streamInProgress)
    }
    // JLaTeXMath takes physical pixels. Match the exact font conversion used
    // by the TextView, including user font scaling and table-cell typography.
    val bodyTextSizePx = with(density) { textStyle.fontSize.toPx() }
    val displayDensity = density.density
    val markwonThemeKey = remember(
        displayDensity,
        bodyTextSizePx,
        textColor,
        linkColor,
        secondaryTextColor,
        outlineColor,
        codeBackgroundColor,
        tableOddRowColor,
        tableEvenRowColor,
        tableHeaderColor,
    ) {
        MarkwonThemeKey(
            density = displayDensity,
            bodyTextSizePx = bodyTextSizePx,
            textColor = textColor,
            linkColor = linkColor,
            secondaryTextColor = secondaryTextColor,
            outlineColor = outlineColor,
            codeBackgroundColor = codeBackgroundColor,
            tableOddRowColor = tableOddRowColor,
            tableEvenRowColor = tableEvenRowColor,
            tableHeaderColor = tableHeaderColor,
        )
    }
    val markwon = remember(context.applicationContext ?: context, markwonThemeKey) {
        MarkwonCache.getOrCreate(context, markwonThemeKey)
    }
    val renderKey = remember(normalizedText, markwonThemeKey, streamInProgress) {
        // Only formula spans have different interactions after streaming.
        Triple(normalizedText, markwonThemeKey, streamInProgress && (
            normalizedText.contains('$') || normalizedText.contains("\\(") || normalizedText.contains("\\[")
        ))
    }
    val bodyLineHeightPx = with(density) { textStyle.lineHeight.toPx() }
    val measuredHeightModifier = if (measuredContentHeightPx > 0) {
        // A newly wrapped line or a resolved formula can grow before the
        // posted height callback. Never cap this frame at the previous height.
        Modifier.heightIn(min = with(density) { measuredContentHeightPx.toDp() })
    } else {
        Modifier
    }
    AndroidView(
        modifier = modifier
            .fillMaxWidth()
            .then(measuredHeightModifier),
        factory = { viewContext ->
            MeasuredMarkdownTextView(viewContext) { contentHeightPx ->
                if (contentHeightPx > 0 && contentHeightPx != measuredContentHeightPx) {
                    measuredContentHeightPx = contentHeightPx
                }
            }.apply {
                layoutParams = android.view.ViewGroup.LayoutParams(
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    android.view.ViewGroup.LayoutParams.WRAP_CONTENT,
                )
                if (textStyle.fontFamily == FontFamily.Serif) typeface = android.graphics.Typeface.SERIF
                setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, bodyTextSizePx)
                setTextColor(textColor)
                setLinkTextColor(linkColor)
                includeFontPadding = false
                maxLines = Int.MAX_VALUE
                ellipsize = null
                setHorizontallyScrolling(false)
                isVerticalScrollBarEnabled = false
                setLineSpacing((bodyLineHeightPx - paint.fontSpacing).coerceAtLeast(0f), 1f)
                setTextIsSelectable(!streamInProgress)
            }
        },
        update = { textView ->
            if (textView.isTextSelectable != !streamInProgress) {
                textView.setTextIsSelectable(!streamInProgress)
            }
            textView.onFormulaClick = { enlarged = it }
            textView.applyTypographyIfNeeded(
                textSizePx = bodyTextSizePx,
                lineHeightPx = bodyLineHeightPx,
                textColor = textColor,
                linkColor = linkColor,
            )
            textView.renderMarkdown(
                markwon = markwon,
                markdown = normalizedText,
                renderKey = renderKey,
                revealAppendedText = revealAppendedText,
                streamInProgress = streamInProgress,
            )
        }
    )
}

private class MeasuredMarkdownTextView(
    context: Context,
    private val onContentHeightChanged: (Int) -> Unit,
) : TextView(context) {
    private var appliedTextSizePx = Float.NaN
    private var appliedLineHeightPx = Float.NaN
    private var appliedTextColor = Int.MIN_VALUE
    private var appliedLinkColor = Int.MIN_VALUE

    fun applyTypographyIfNeeded(
        textSizePx: Float,
        lineHeightPx: Float,
        textColor: Int,
        linkColor: Int,
    ) {
        if (appliedTextSizePx != textSizePx || appliedLineHeightPx != lineHeightPx) {
            appliedTextSizePx = textSizePx
            appliedLineHeightPx = lineHeightPx
            setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, textSizePx)
            setLineSpacing((lineHeightPx - paint.fontSpacing).coerceAtLeast(0f), 1f)
        }
        if (appliedTextColor != textColor) {
            appliedTextColor = textColor
            setTextColor(textColor)
        }
        if (appliedLinkColor != linkColor) {
            appliedLinkColor = linkColor
            setLinkTextColor(linkColor)
        }
    }

    private var currentRenderKey: Any? = null
    private var currentRenderer: Markwon? = null
    private var reportedContentHeight = 0
    private var pendingContentHeight = 0
    private val notifyContentHeightRunnable = Runnable {
        val height = pendingContentHeight
        if (height > 0 && height != reportedContentHeight) {
            reportedContentHeight = height
            onContentHeightChanged(height)
        }
    }
    private var acceptedText = ""
    private data class Ink(val start: Int, val end: Int, val time: Long,
                           val position: Float, val precedingTime: Long?)
    private val ink = mutableListOf<Ink>()
    private var streamWasInProgress = false
    private var completedAt: Long? = null
    private fun remaining(segment: Ink, now: Long) = WaterSurfaceReveal.remaining(
        now - segment.time, segment.position, completedAt?.let { now - it },
        segment.precedingTime?.let { now - it })
    private val inkFrame = object : Runnable {
        override fun run() {
            val now = android.os.SystemClock.uptimeMillis()
            ink.removeAll { remaining(it, now) <= 0f }
            val spans = text as? android.text.Spannable
            spans?.getSpans(0, spans.length, WaterInk::class.java)
                ?.filter { remaining(it.ink, now) <= 0f }?.forEach { spans.removeSpan(it) }
            invalidate()
            if (ink.isNotEmpty() && isAttachedToWindow) postOnAnimation(this)
        }
    }
    private inner class WaterInk(val ink: Ink) : android.text.style.CharacterStyle() {
        override fun updateDrawState(paint: android.text.TextPaint) {
            val remaining = remaining(ink, android.os.SystemClock.uptimeMillis())
            // Draw only, leaving line measurement and scroll anchors unchanged.
            paint.baselineShift += (remaining * 2.5f * resources.displayMetrics.density).toInt()
            val alphaScale = WaterSurfaceReveal.initialAlpha +
                (1f - WaterSurfaceReveal.initialAlpha) * (1f - remaining)
            paint.alpha = (paint.alpha * alphaScale).toInt().coerceIn(0, 255)
        }
    }
    override fun onDetachedFromWindow() {
        removeCallbacks(inkFrame)
        removeCallbacks(notifyContentHeightRunnable)
        super.onDetachedFromWindow()
    }

    var onFormulaClick: ((FormulaPreview) -> Unit)? = null
    private var pressedLinkSpan: android.text.style.ClickableSpan? = null

    private fun findClickableSpanAt(event: android.view.MotionEvent): android.text.style.ClickableSpan? {
        val spanned = text as? android.text.Spanned ?: return null
        val textLayout = layout ?: return null
        val x = event.x - totalPaddingLeft + scrollX
        val y = event.y - totalPaddingTop + scrollY
        if (y < 0f || y >= textLayout.height) return null
        val line = textLayout.getLineForVertical(y.toInt())
        if (x < textLayout.getLineLeft(line) || x > textLayout.getLineRight(line)) return null
        val offset = textLayout.getOffsetForHorizontal(line, x)
        return spanned.getSpans(offset, offset, android.text.style.ClickableSpan::class.java).firstOrNull()
    }

    @android.annotation.SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: android.view.MotionEvent): Boolean {
        // Selectable TextView handles both link taps and long-press selection.
        if (isTextSelectable) return super.onTouchEvent(event)
        val spanned = text as? android.text.Spanned
        val hasLinks = spanned?.getSpans(0, spanned.length, android.text.style.ClickableSpan::class.java)
            ?.isNotEmpty() == true
        if (hasLinks) {
            when (event.actionMasked) {
                android.view.MotionEvent.ACTION_DOWN -> {
                    val span = findClickableSpanAt(event)
                    pressedLinkSpan = span
                    if (span != null) return true
                }
                android.view.MotionEvent.ACTION_UP -> {
                    val target = pressedLinkSpan
                    pressedLinkSpan = null
                    if (target != null && findClickableSpanAt(event) === target) {
                        target.onClick(this)
                        return true
                    }
                }
                android.view.MotionEvent.ACTION_CANCEL -> {
                    pressedLinkSpan = null
                }
                else -> if (pressedLinkSpan != null) return true
            }
        }
        return false
    }

    fun renderMarkdown(
        markwon: Markwon,
        markdown: String,
        renderKey: Any,
        revealAppendedText: Boolean,
        streamInProgress: Boolean,
    ) {
        val now = android.os.SystemClock.uptimeMillis()
        if (streamInProgress) completedAt = null
        else if (streamWasInProgress) completedAt = now
        streamWasInProgress = streamInProgress
        if (!revealAppendedText) {
            ink.clear(); removeCallbacks(inkFrame)
            val spans = text as? android.text.Spannable
            spans?.getSpans(0, spans.length, WaterInk::class.java)?.forEach { spans.removeSpan(it) }
        }
        if (currentRenderKey == renderKey) {
            if (ink.isNotEmpty()) {
                removeCallbacks(inkFrame)
                postOnAnimation(inkFrame)
                invalidate()
            }
            return
        }
        currentRenderKey = renderKey
        val parsed = markwon.toMarkdown(markdown)
        val formulas = parsed.getSpans(0, parsed.length, JLatexAsyncDrawableSpan::class.java)
        // Reuse only resolved spans in the same view, at the same offset and
        // with the same renderer. Never share a drawable between attached views.
        val previous = (text as? android.text.Spanned)?.takeIf {
            currentRenderer === markwon && formulas.isNotEmpty()
        }
        val ready = previous?.getSpans(0, previous.length, FormulaSpan::class.java)
            ?.filter { it.drawable.hasResult() }
            ?.associateBy { previous.getSpanStart(it) }
        currentRenderer = markwon
        // Markwon inserts a full blank line between paragraphs. Scale only
        // that separator so copying and streaming offsets remain unchanged.
        val compactBreaks = typeface == android.graphics.Typeface.SERIF && parsed.contains("\n\n")
        val rendered = if (formulas.isEmpty() && !compactBreaks) parsed else android.text.SpannableStringBuilder(parsed).apply {
            if (compactBreaks) {
                for (index in 1 until parsed.length) {
                    if (parsed[index] == '\n' && parsed[index - 1] == '\n') {
                        setSpan(
                            android.text.style.RelativeSizeSpan(0.32f),
                            index, index + 1, android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE,
                        )
                    }
                }
            }
            for (formula in formulas) {
                val start = getSpanStart(formula)
                val cached = ready?.get(start)?.takeIf {
                    it.block == (formula.javaClass == JLatexAsyncDrawableSpan::class.java) &&
                        it.drawable.destination == formula.drawable.destination
                }
                val span = cached ?: FormulaSpan(markwon.configuration().theme(), formula, streamInProgress)
                val end = getSpanEnd(formula)
                setSpan(span, start, end, getSpanFlags(formula))
                if (!streamInProgress && getSpans(start, end, android.text.style.ClickableSpan::class.java).isEmpty()) {
                    setSpan(object : android.text.style.ClickableSpan() {
                        override fun updateDrawState(ds: android.text.TextPaint) = Unit
                        override fun onClick(widget: android.view.View) {
                            val result = span.drawable.result ?: return
                            if (result.intrinsicWidth > 0 && !result.bounds.isEmpty) {
                                onFormulaClick?.invoke(FormulaPreview(result, span.drawable.destination))
                            }
                        }
                    }, start, end, android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                }
                removeSpan(formula)
            }
        }
        markwon.setParsedMarkdown(this, rendered)
        // Markwon replaces the selection movement method on every render.
        movementMethod = if (isTextSelectable) android.text.method.ArrowKeyMovementMethod.getInstance() else null
        isClickable = isTextSelectable
        isLongClickable = isTextSelectable
        pressedLinkSpan = null
        val next = text.toString()
        if (revealAppendedText && (streamInProgress || acceptedText.isNotEmpty()) &&
            android.animation.ValueAnimator.areAnimatorsEnabled() && next.startsWith(acceptedText)) {
            ink.removeAll { remaining(it, now) <= 0f }
            val start = acceptedText.length
            val precedingTime = ink.lastOrNull()?.time
            val boundaries = android.icu.text.BreakIterator.getCharacterInstance(java.util.Locale.ROOT)
            boundaries.setText(next)
            // A combining mark / ZWJ continuation can extend the previous delta's
            // last grapheme. Settle that cluster instead of splitting its shaping.
            var index = if (boundaries.isBoundary(start)) start else {
                ink.clear()
                boundaries.following(start)
            }
            val ranges = mutableListOf<Pair<Int, Int>>()
            while (index in 0 until next.length) {
                var end = index
                repeat(4) {
                    val following = boundaries.following(end)
                    if (following != android.icu.text.BreakIterator.DONE) end = following
                }
                if (end <= index) break
                ranges.add(index to end)
                index = end
            }
            val additions = ranges.takeLast(WaterSurfaceReveal.maximumSegments)
            if (additions.size < ranges.size) ink.clear()
            additions.forEachIndexed { position, (from, to) ->
                ink.add(Ink(from, to, now, position.toFloat() / maxOf(1, additions.size - 1), precedingTime))
            }
            if (ink.size > WaterSurfaceReveal.maximumSegments) {
                ink.subList(0, ink.size - WaterSurfaceReveal.maximumSegments).clear()
            }
        } else ink.clear()
        acceptedText = next
        if (ink.isNotEmpty()) {
            val spans = android.text.SpannableString(text)
            for (segment in ink) spans.setSpan(WaterInk(segment), segment.start, segment.end, android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            setText(spans, BufferType.SPANNABLE)
            removeCallbacks(inkFrame); postOnAnimation(inkFrame)
        }
        requestLayout()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        // AndroidView can first be measured while the TextView is still empty and
        // retain the viewport's finite height after Markwon installs its Spanned
        // content. Measure the document at the exact Compose width but with an
        // unbounded vertical axis so LazyColumn owns scrolling and receives the
        // complete rendered height.
        val contentHeightSpec = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        super.onMeasure(widthMeasureSpec, contentHeightSpec)
        val contentHeight = measuredHeight
        if (contentHeight > 0 && contentHeight != reportedContentHeight && contentHeight != pendingContentHeight) {
            pendingContentHeight = contentHeight
            removeCallbacks(notifyContentHeightRunnable)
            post(notifyContentHeightRunnable)
        }
    }
}

internal fun containsCjkInLatex(latex: String): Boolean =
    latex.any { ch ->
        val code = ch.code
        code in 0x2E80..0x9FFF || code in 0xAC00..0xD7AF || code in 0xF900..0xFAFF || code in 0xFF00..0xFFEF
    }

internal fun renderCjkLatexReadableFallback(latex: String): String {
    var out = latex.trim()
    // Unwrap common text/roman commands while preserving inner CJK text cleanly
    val textCmdRegex = Regex("""\\(?:text|textrm|mathrm|textbf|operatorname|mbox)\{([^{}]*)\}""")
    repeat(3) {
        out = textCmdRegex.replace(out) { it.groupValues[1] }
    }
    // Convert subscript/superscript braces to readable inline typography
    out = Regex("""_\{([^{}]+)\}""").replace(out) { "_${it.groupValues[1]}" }
    out = Regex("""\^\{([^{}]+)\}""").replace(out) { "^${it.groupValues[1]}" }
    val symbols = listOf(
        "\\qquad" to "  ",
        "\\quad" to " ",
        "\\cdot" to "·",
        "\\times" to "×",
        "\\lambda" to "λ",
        "\\alpha" to "α",
        "\\beta" to "β",
        "\\gamma" to "γ",
        "\\delta" to "δ",
        "\\Delta" to "Δ",
        "\\epsilon" to "ε",
        "\\theta" to "θ",
        "\\sigma" to "σ",
        "\\Sigma" to "Σ",
        "\\sum" to "∑",
        "\\approx" to "≈",
        "\\le" to "≤",
        "\\ge" to "≥",
        "\\neq" to "≠",
        "\\top" to "ᵀ",
        "\\mathcal" to "",
        "\\mathbf" to "",
        "\\ " to " "
    )
    for ((cmd, repl) in symbols) {
        out = out.replace(cmd, repl)
    }
    return out.replace("{", "").replace("}", "").replace(Regex("""\s{2,}"""), " ").trim()
}

private val SHELL_VAR_PATH_PREFIX_REGEX =
    Regex("""^(?:\{[A-Za-z_][A-Za-z0-9_]*\}|[A-Za-z_][A-Za-z0-9_]*)(?:[/\\:.-][A-Za-z0-9_./:~-]*[/\\:.-]|[/\\:.-])$""")
private val SHELL_ENV_IDENT_REGEX = Regex("""^[A-Z_][A-Z0-9_]{1,}$""")
private val CURRENCY_BODY_REGEX =
    Regex("""^\d[\d,]*(?:\.\d+)?(?:/[A-Za-z]+|\s*(?:USD|EUR|GBP|CNY|JPY|CAD|AUD|k|K|M|B|m|b)\b)?[,;:/-]$""")

private val HTML_LINE_BREAK_REGEX = Regex("""<br\s*/?>""", RegexOption.IGNORE_CASE)
private val MARKDOWN_HEADING_REGEX = Regex("^(#{1,6})\\s+(.+)")
private val MARKDOWN_HR_REGEX = Regex("^[-*_]{3,}\\s*$")
private val MARKDOWN_UNORDERED_LIST_REGEX = Regex("^\\s*[-*]\\s+.+")
private val MARKDOWN_UNORDERED_LIST_PREFIX_REGEX = Regex("^\\s*[-*]\\s+")
private val MARKDOWN_ORDERED_LIST_REGEX = Regex("^\\s*\\d+\\.\\s+.+")
private val MARKDOWN_ORDERED_LIST_PREFIX_REGEX = Regex("^\\s*\\d+\\.\\s+")
private val INLINE_CODE_REGEX = Regex("`([^`]+)`")
private val INLINE_BOLD_REGEX = Regex("\\*\\*(.+?)\\*\\*|__(.+?)__")
private val INLINE_ITALIC_REGEX = Regex("(?<!\\*)\\*(?!\\*)(.+?)(?<!\\*)\\*(?!\\*)|(?<!_)_(?!_)(.+?)(?<!_)_(?!_)")
private val INLINE_STRIKETHROUGH_REGEX = Regex("~~(.+?)~~")
private val INLINE_LINK_REGEX = Regex("\\[(.+?)\\]\\((.+?)\\)")

internal fun normalizeHtmlLineBreaks(text: String): String {
    if (!text.contains('<')) return text
    val builder = StringBuilder(text.length)
    var i = 0
    var openFenceChar: Char? = null
    var openFenceLen = 0
    while (i < text.length) {
        val atLineStart = i == 0 || text[i - 1] == '\n'
        if (atLineStart) {
            var pos = i
            while (pos < text.length && (text[pos] == ' ' || text[pos] == '\t')) pos++
            val ch = text.getOrNull(pos)
            if (ch == '`' || ch == '~') {
                var fenceEnd = pos
                while (fenceEnd < text.length && text[fenceEnd] == ch) fenceEnd++
                val fenceLen = fenceEnd - pos
                if (fenceLen >= 3) {
                    val lineEnd = text.indexOf('\n', fenceEnd).let { if (it < 0) text.length else it }
                    val restOfLine = text.substring(fenceEnd, lineEnd)
                    if (openFenceChar == null) {
                        if (ch == '~' || !restOfLine.contains('`')) {
                            openFenceChar = ch
                            openFenceLen = fenceLen
                            val copyEnd = if (lineEnd < text.length) lineEnd + 1 else lineEnd
                            builder.append(text, i, copyEnd)
                            i = copyEnd
                            continue
                        }
                    } else if (ch == openFenceChar && fenceLen >= openFenceLen && restOfLine.isBlank()) {
                        openFenceChar = null
                        openFenceLen = 0
                        val copyEnd = if (lineEnd < text.length) lineEnd + 1 else lineEnd
                        builder.append(text, i, copyEnd)
                        i = copyEnd
                        continue
                    }
                }
            }
            if (openFenceChar != null) {
                val lineEnd = text.indexOf('\n', i).let { if (it < 0) text.length else it + 1 }
                builder.append(text, i, lineEnd)
                i = lineEnd
                continue
            }
        }
        if (openFenceChar == null && text[i] == '`') {
            var tickEnd = i
            while (tickEnd < text.length && text[tickEnd] == '`') tickEnd++
            val tickCount = tickEnd - i
            val closing = findClosingBackticks(text, tickEnd, tickCount)
            if (closing >= tickEnd) {
                builder.append(text, i, closing + tickCount)
                i = closing + tickCount
                continue
            }
            builder.append(text, i, tickEnd)
            i = tickEnd
            continue
        }
        if (openFenceChar == null && text[i] == '<') {
            val match = HTML_LINE_BREAK_REGEX.matchAt(text, i)
            if (match != null) {
                builder.append('\n')
                i = match.range.last + 1
                continue
            }
        }
        builder.append(text[i])
        i++
    }
    return builder.toString()
}

internal fun normalizeLatexForMarkwon(
    markdown: String,
    streaming: Boolean = false,
    previewLabel: String? = null,
): String {
    val source = normalizeHtmlLineBreaks(markdown)
    val builder = StringBuilder(source.length)
    fun appendFormula(body: String) {
        when {
            previewLabel != null -> {
                // Keep simple expressions searchable by sight. A single-line preview
                // cannot lay out TeX commands, fractions or alignment environments.
                if (body.length <= 48 && body.none { it in "\\{}\n" }) builder.append(body)
                else builder.append(previewLabel)
            }
            containsCjkInLatex(body) -> builder.append(renderCjkLatexReadableFallback(body))
            else -> builder.append("$$").append(body).append("$$")
        }
    }
    // Only the transient rendering is abbreviated. A final, failed or cancelled
    // response is always parsed again from the full original Markdown.
    fun pending(start: Int): Boolean = (streaming || previewLabel != null) &&
        source.length - start <= 512 && source.indexOf("\n\n", start) < 0
    fun finishPending(): String = builder.append(previewLabel ?: "…").toString()

    var i = 0
    var inFence = false
    while (i < source.length) {
        if (source.startsWith("```", i) || source.startsWith("~~~", i)) {
            inFence = !inFence
            val marker = source.substring(i, i + 3)
            builder.append(marker)
            i += 3
            continue
        }
        if (!inFence && source[i] == '`') {
            var tickEnd = i
            while (tickEnd < source.length && source[tickEnd] == '`') tickEnd++
            val tickCount = tickEnd - i
            val closing = findClosingBackticks(source, tickEnd, tickCount)
            if (closing >= tickEnd) {
                builder.append(source, i, closing + tickCount)
                i = closing + tickCount
                continue
            }
            builder.append(source, i, tickEnd)
            i = tickEnd
            continue
        }
        val closing = when {
            inFence -> null
            source.startsWith("\\[", i) -> "\\]"
            source.startsWith("\\(", i) -> "\\)"
            source.startsWith("$$", i) -> "$$"
            else -> null
        }
        if (closing != null) {
            val close = source.indexOf(closing, i + 2)
            val newline = if (closing == "\\)") source.indexOf('\n', i + 2) else -1
            if (close > i + 2 && (newline < 0 || close < newline)) {
                appendFormula(source.substring(i + 2, close))
                i = close + 2
                continue
            }
            if (close < 0 && newline < 0 && pending(i)) return finishPending()
        }
        if (!inFence &&
            source[i] == '$' &&
            (i == 0 || source[i - 1] != '\\') &&
            !source.startsWith("$$", i) &&
            i + 1 < source.length &&
            !source[i + 1].isWhitespace()
        ) {
            val close = findClosingSingleDollar(source, i + 1)
            if (close > i + 1) {
                val body = source.substring(i + 1, close)
                if (!isLikelyNonMathDollarSpan(source, i, close, body)) {
                    appendFormula(body)
                    i = close + 1
                    continue
                }
            } else if (close < 0 && pending(i) && source[i + 1] == '\\' && source.indexOf('\n', i) < 0) {
                // A bare dollar or currency amount is not a formula.
                return finishPending()
            }
        }
        builder.append(source[i])
        i++
    }
    return builder.toString()
}

private fun findClosingBackticks(source: String, start: Int, tickCount: Int): Int {
    var i = start
    while (i < source.length) {
        if (source[i] == '\n' && i + 1 < source.length && source[i + 1] == '\n') return -1
        if (source[i] == '`') {
            var end = i
            while (end < source.length && source[end] == '`') end++
            if (end - i == tickCount) return i
            i = end
            continue
        }
        i++
    }
    return -1
}

private fun findClosingSingleDollar(source: String, start: Int): Int {
    var i = start
    while (i < source.length) {
        if (source[i] == '\n') return -1
        if (source[i] == '$' && (i == 0 || source[i - 1] != '\\')) {
            // Pandoc/GitHub inline math rules:
            // - closing $ must not be part of $$
            // - closing $ must not be preceded by whitespace
            // - closing $ must not be followed by a digit (currency like $10-$20)
            // Stop at the first unescaped $ so prose like "$10 and $x+y$" never swallows "$10 and ".
            val isDouble = source.startsWith("$$", i) || (i > 0 && source[i - 1] == '$')
            val precededByWhitespace = i > start && source[i - 1].isWhitespace()
            val followedByDigit = i + 1 < source.length && source[i + 1].isDigit()
            return if (!isDouble && !precededByWhitespace && !followedByDigit) i else -1
        }
        i++
    }
    return -1
}

private fun isLikelyNonMathDollarSpan(
    source: String,
    openIndex: Int,
    closeIndex: Int,
    body: String,
): Boolean {
    val nextChar = source.getOrNull(closeIndex + 1)
    val nextStartsIdent = nextChar != null && (nextChar in 'A'..'Z' || nextChar in 'a'..'z' || nextChar == '_' || nextChar == '{')
    // Shell variables and path compositions like $HOME/$USER, ${HOME}/${USER}, $PATH:$HOME, $HOME$USER
    if (nextStartsIdent) {
        if (SHELL_VAR_PATH_PREFIX_REGEX.matches(body)) return true
        if ((nextChar in 'A'..'Z' || nextChar == '_') && SHELL_ENV_IDENT_REGEX.matches(body)) {
            return true
        }
    }
    // Currency fragments like "$10,$x$" or "$10/mo-$free"
    if (CURRENCY_BODY_REGEX.matches(body)) return true
    if (source.getOrNull(openIndex + 1)?.isDigit() == true &&
        nextChar != null &&
        (nextChar in 'A'..'Z' || nextChar in 'a'..'z') &&
        body.any { it == '/' || it == ',' } &&
        body.none { it == '\\' || it == '=' || it == '^' || it == '_' || it == '+' }
    ) {
        return true
    }
    return false
}

val StreamingMarkdownPresentedTextKey =
    SemanticsPropertyKey<String>("StreamingMarkdownPresentedText")
var SemanticsPropertyReceiver.streamingMarkdownPresentedText by
    StreamingMarkdownPresentedTextKey

@Composable
fun SmoothStreamingMarkdownRenderer(
    text: String,
    modifier: Modifier = Modifier,
    isStreaming: Boolean = true,
    revealOnFirstComposition: Boolean = false,
) {
    var hasStreamed by remember { mutableStateOf(isStreaming || revealOnFirstComposition) }
    LaunchedEffect(isStreaming) { if (isStreaming) hasStreamed = true }
    // Keep the same TextView, paragraph grouping and keys through the last frame.
    MarkdownRenderer(
        text = text,
        modifier = modifier.semantics { streamingMarkdownPresentedText = text },
        replyProse = true,
        revealAppendedText = hasStreamed || isStreaming,
        streamInProgress = isStreaming,
        enableMermaid = !isStreaming,
    )
}

internal fun stabilizeStreamingMarkdownTail(source: String): String {
    if (source.isEmpty()) return source
    val inlineSource = markdownOutsideFences(source)
    val suffix = buildString {
        if (inlineSource.count { it == '`' }.isOdd()) append('`')
        if (countOccurrences(inlineSource, "**").isOdd()) append("**")
        if (countOccurrences(inlineSource, "__").isOdd()) append("__")
        if (countOccurrences(inlineSource, "~~").isOdd()) append("~~")
    }
    return source + suffix
}

private fun markdownOutsideFences(source: String): String = buildString {
    var openFence: Char? = null
    var openFenceCount = 0
    source.lines().forEach { line ->
        val trimmed = line.trimStart()
        val markerCharacter = trimmed.firstOrNull()
            ?.takeIf { it == '`' || it == '~' }
        val markerCount = markerCharacter
            ?.let { character -> trimmed.takeWhile { it == character }.length }
            ?: 0
        val isFenceLine = markerCharacter != null && markerCount >= 3

        if (openFence == null) {
            if (isFenceLine) {
                openFence = markerCharacter
                openFenceCount = markerCount
            } else {
                appendLine(line)
            }
        } else if (
            markerCharacter == openFence &&
            markerCount >= openFenceCount &&
            trimmed.drop(markerCount).isBlank()
        ) {
            openFence = null
            openFenceCount = 0
        }
    }
}

/**
 * Splits a GFM table row on unescaped pipes outside inline code spans. Outer pipes are optional;
 * `\|` yields a literal pipe.
 */
internal fun splitMarkdownTableRow(line: String): List<String> {
    val text = line.trim()
    val cells = mutableListOf<String>()
    val current = StringBuilder()
    var inCode = false
    var i = 0
    while (i < text.length) {
        val c = text[i]
        when {
            c == '\\' && i + 1 < text.length && text[i + 1] == '|' -> { current.append('|'); i++ }
            c == '`' -> { inCode = !inCode; current.append(c) }
            c == '|' && !inCode -> { cells.add(current.toString().trim()); current.clear() }
            else -> current.append(c)
        }
        i++
    }
    cells.add(current.toString().trim())
    var from = 0
    var to = cells.size
    if (text.startsWith("|") && cells.isNotEmpty()) from = 1
    if (to > from && text.endsWith("|") && !text.endsWith("\\|")) to -= 1
    return cells.subList(from, to).toList()
}

/** Shared per-column width estimate (in dp) so every row of a table aligns. */
internal fun markdownTableColumnWidthsDp(header: List<String>, rows: List<List<String>>): List<Int> {
    val columns = maxOf(header.size, rows.maxOfOrNull { it.size } ?: 0)
    return List(columns) { col ->
        val longest = (listOf(header) + rows).maxOf { (it.getOrNull(col) ?: "").length }
        (longest * 8 + 16).coerceIn(84, 220)
    }
}

private fun hasEstablishedMarkdownTable(lines: List<String>): Boolean =
    lines.indices.any { index ->
        index > 0 && lines[index - 1].contains('|') && isMarkdownTableDivider(lines[index])
    }

internal fun isMarkdownTableDivider(line: String): Boolean {
    if (!line.contains('|')) return false
    val cells = splitMarkdownTableRow(line)
    return cells.isNotEmpty() && cells.all { cell ->
        val core = cell.trim().trim(':')
        core.length >= 3 && core.all { it == '-' }
    }
}

private fun countOccurrences(source: String, marker: String): Int {
    var count = 0
    var index = 0
    while (index <= source.length - marker.length) {
        if (source.startsWith(marker, index)) {
            count += 1
            index += marker.length
        } else {
            index += 1
        }
    }
    return count
}

private fun Int.isOdd(): Boolean = this % 2 != 0

// ---- Block types ----

sealed class MarkdownBlock {
    data class Heading(val level: Int, val text: String) : MarkdownBlock()
    data class Paragraph(val inlines: List<MarkdownInline>) : MarkdownBlock()
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock()
    data class UnorderedList(val items: List<List<MarkdownInline>>) : MarkdownBlock()
    data class OrderedList(val items: List<List<MarkdownInline>>, val start: Int = 1) : MarkdownBlock()
    data class Blockquote(val text: String) : MarkdownBlock()
    data object HorizontalRule : MarkdownBlock()
    data class Table(val header: List<String>, val rows: List<List<String>>) : MarkdownBlock()
}

sealed class MarkdownInline {
    data class Text(val content: String) : MarkdownInline()
    data class Bold(val content: String) : MarkdownInline()
    data class Italic(val content: String) : MarkdownInline()
    data class Strikethrough(val content: String) : MarkdownInline()
    data class Code(val content: String) : MarkdownInline()
    data class Link(val text: String, val url: String) : MarkdownInline()
    data object SoftBreak : MarkdownInline()
}

// ---- Parser ----

fun parseMarkdownBlocks(text: String): List<MarkdownBlock> {
    val lines = text.lines()
    val blocks = mutableListOf<MarkdownBlock>()
    var i = 0

    while (i < lines.size) {
        val line = lines[i].trimEnd()

        if (line.isBlank()) { i++; continue }

        // Fenced code block
        if (line.startsWith("```") || line.startsWith("~~~")) {
            val fence = line.takeWhile { it == line.first() }
            val lang = line.removePrefix(fence).trim()
            val codeLines = mutableListOf<String>()
            i++
            while (i < lines.size && !lines[i].trimStart().startsWith(fence)) {
                codeLines.add(lines[i])
                i++
            }
            blocks.add(MarkdownBlock.CodeBlock(lang.ifEmpty { null }, codeLines.joinToString("\n")))
            i++ // skip closing ```
            continue
        }

        // Heading
        val headingMatch = MARKDOWN_HEADING_REGEX.find(line)
        if (headingMatch != null) {
            blocks.add(MarkdownBlock.Heading(
                level = headingMatch.groupValues[1].length,
                text = headingMatch.groupValues[2]
            ))
            i++; continue
        }

        // Horizontal rule
        if (line.matches(MARKDOWN_HR_REGEX)) {
            blocks.add(MarkdownBlock.HorizontalRule)
            i++; continue
        }

        // Blockquote
        if (line.startsWith("> ")) {
            blocks.add(MarkdownBlock.Blockquote(line.removePrefix("> ")))
            i++; continue
        }

        // Table
        val tableByOuterPipes = line.startsWith("|") && line.endsWith("|")
        val tableByDivider = line.contains('|') && i + 1 < lines.size && isMarkdownTableDivider(lines[i + 1])
        if (tableByOuterPipes || tableByDivider) {
            val header = splitMarkdownTableRow(line).map(::normalizeHtmlLineBreaks)
            i++
            // Skip separator line
            if (i < lines.size && isMarkdownTableDivider(lines[i])) i++
            val rows = mutableListOf<List<String>>()
            while (i < lines.size && lines[i].isNotBlank() && lines[i].contains('|')) {
                rows.add(splitMarkdownTableRow(lines[i]).map(::normalizeHtmlLineBreaks))
                i++
            }
            blocks.add(MarkdownBlock.Table(header, rows))
            continue
        }

        // Unordered list
        if (line.matches(MARKDOWN_UNORDERED_LIST_REGEX)) {
            val items = mutableListOf<List<MarkdownInline>>()
            while (i < lines.size && lines[i].matches(MARKDOWN_UNORDERED_LIST_REGEX)) {
                items.add(parseInline(lines[i].replaceFirst(MARKDOWN_UNORDERED_LIST_PREFIX_REGEX, "")))
                i++
            }
            blocks.add(MarkdownBlock.UnorderedList(items))
            continue
        }

        // Ordered list
        if (line.matches(MARKDOWN_ORDERED_LIST_REGEX)) {
            val items = mutableListOf<List<MarkdownInline>>()
            while (i < lines.size && lines[i].matches(MARKDOWN_ORDERED_LIST_REGEX)) {
                items.add(parseInline(lines[i].replaceFirst(MARKDOWN_ORDERED_LIST_PREFIX_REGEX, "")))
                i++
            }
            blocks.add(MarkdownBlock.OrderedList(items))
            continue
        }

        // Paragraph (accumulate until blank line or block element)
        val paraLines = mutableListOf<String>()
        while (i < lines.size &&
               lines[i].isNotBlank() &&
               !lines[i].startsWith("#") &&
               !lines[i].startsWith("```") &&
               !lines[i].startsWith("> ") &&
               !lines[i].startsWith("|") &&
               !lines[i].matches(MARKDOWN_UNORDERED_LIST_REGEX) &&
               !lines[i].matches(MARKDOWN_ORDERED_LIST_REGEX)
        ) {
            paraLines.add(lines[i].trimEnd())
            i++
        }
        if (paraLines.isNotEmpty()) {
            blocks.add(MarkdownBlock.Paragraph(parseInline(paraLines.joinToString("\n"))))
        } else {
            // A partial block marker is still visible text, not a completed block.
            blocks.add(MarkdownBlock.Paragraph(parseInline(lines[i])))
            i++
        }
    }

    return blocks
}

fun parseInline(text: String): List<MarkdownInline> {
    return buildList {
        text.split('\n').forEachIndexed { index, line ->
            addAll(parseInlineLine(line))
            if (index < text.count { it == '\n' }) add(MarkdownInline.SoftBreak)
        }
    }
}

private fun parseInlineLine(text: String): List<MarkdownInline> {
    val result = mutableListOf<MarkdownInline>()
    var remaining = text

    while (remaining.isNotEmpty()) {
        // Inline code: `text`
        val codeMatch = INLINE_CODE_REGEX.find(remaining)
        // Bold: **text** or __text__
        val boldMatch = INLINE_BOLD_REGEX.find(remaining)
        // Italic: *text* or _text_ (but not **)
        val italicMatch = INLINE_ITALIC_REGEX.find(remaining)
        // Strikethrough: ~~text~~
        val strikethroughMatch = INLINE_STRIKETHROUGH_REGEX.find(remaining)
        // Link: [text](url)
        val linkMatch = INLINE_LINK_REGEX.find(remaining)

        val matches = listOfNotNull(
            codeMatch?.let { it.range.first to it },
            boldMatch?.let { it.range.first to it },
            italicMatch?.let { it.range.first to it },
            strikethroughMatch?.let { it.range.first to it },
            linkMatch?.let { it.range.first to it }
        ).sortedBy { it.first }

        if (matches.isEmpty()) {
            result.add(MarkdownInline.Text(remaining))
            break
        }

        val (pos, match) = matches.first()
        if (pos > 0) {
            result.add(MarkdownInline.Text(remaining.substring(0, pos)))
        }

        var after = match.range.last + 1
        when {
            match.value.startsWith("`") -> {
                result.add(MarkdownInline.Code(match.groupValues[1]))
            }
            match.value.startsWith("**") || match.value.startsWith("__") -> {
                result.add(MarkdownInline.Bold(match.groupValues.getOrElse(1) { match.groupValues[2] }))
            }
            match.value.startsWith("~") -> {
                result.add(MarkdownInline.Strikethrough(match.groupValues[1]))
            }
            match.value.startsWith("[") -> {
                // The first closing parenthesis may belong to the URL itself.
                val start = match.groups[2]!!.range.first
                var depth = 1
                var end = start
                while (end < remaining.length && depth > 0) {
                    when (remaining[end++]) {
                        '(' -> depth++
                        ')' -> depth--
                    }
                }
                if (depth == 0) {
                    after = end
                    result.add(MarkdownInline.Link(match.groupValues[1], remaining.substring(start, end - 1)))
                } else {
                    result.add(MarkdownInline.Text(match.value))
                }
            }
            else -> {
                result.add(MarkdownInline.Italic(match.groupValues.getOrElse(1) { match.groupValues[2] }))
            }
        }

        remaining = remaining.substring(after)
    }

    if (result.isEmpty()) {
        result.add(MarkdownInline.Text(text))
    }
    return result
}

// ---- Renderers ----

@Composable
fun MarkdownHeading(block: MarkdownBlock.Heading) {
    val style = when (block.level) {
        1 -> MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.Bold)
        2 -> MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold)
        3 -> MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold)
        4 -> MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold)
        5 -> MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold)
        else -> MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.SemiBold)
    }
    Text(block.text, style = style)
}

@Composable
fun MarkdownParagraph(block: MarkdownBlock.Paragraph) {
    val annotatedText = buildInlineAnnotatedString(block.inlines)
    // Text dispatches LinkAnnotation.Url directly, including accessibility actions.
    Text(text = annotatedText, style = MaterialTheme.typography.bodyMedium)
}

@Composable
fun MarkdownCodeBlock(block: MarkdownBlock.CodeBlock) {
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f))
            .border(0.5.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.16f), RoundedCornerShape(12.dp))
    ) {
        val narrow = maxWidth < 600.dp
        var wrap by remember(narrow) { mutableStateOf(narrow) }
        val horizontal = rememberScrollState()
        Column {
            // Header bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.62f))
                    .padding(horizontal = 12.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    block.language ?: stringResource(R.string.markdown_code_block_default_label),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f)
                )
                IconToggleButton(checked = wrap, onCheckedChange = { wrap = it },
                    modifier = Modifier.size(48.dp).testTag("chat.code.wrap"),
                    colors = androidx.compose.material3.IconButtonDefaults.iconToggleButtonColors(
                        checkedContainerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.09f),
                        checkedContentColor = MaterialTheme.colorScheme.onSurface,
                    ),
                ) {
                    Icon(Icons.AutoMirrored.Filled.WrapText, stringResource(R.string.markdown_wrap_lines), Modifier.size(19.dp))
                }
                MessageCopyAction(block.code, compact = true)
            }
            // Code content
            Text(
                text = block.code,
                modifier = Modifier
                    .then(if (wrap) Modifier.fillMaxWidth() else Modifier.horizontalScroll(horizontal))
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodySmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontSize = 13.sp,
                    lineHeight = 20.sp,
                ),
                color = MaterialTheme.colorScheme.onSurface
            )
        }
    }
}

@Composable
fun MarkdownList(block: MarkdownBlock.UnorderedList) {
    Column {
        block.items.forEachIndexed { i, item ->
            Row(modifier = Modifier.padding(start = 8.dp)) {
                Text("•", style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.width(8.dp))
                Text(
                    buildInlineAnnotatedString(item),
                    style = MaterialTheme.typography.bodyMedium
                )
            }
            if (i < block.items.size - 1) Spacer(Modifier.height(5.dp))
        }
    }
}

@Composable
fun MarkdownOrderedList(block: MarkdownBlock.OrderedList) {
    Column {
        block.items.forEachIndexed { i, item ->
            Row(modifier = Modifier.padding(start = 8.dp)) {
                Text("${i + block.start}.", style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.width(8.dp))
                Text(
                    buildInlineAnnotatedString(item),
                    style = MaterialTheme.typography.bodyMedium
                )
            }
            if (i < block.items.size - 1) Spacer(Modifier.height(5.dp))
        }
    }
}

@Composable
fun MarkdownBlockquote(block: MarkdownBlock.Blockquote) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .clip(RoundedCornerShape(4.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f))
    ) {
        Box(
            modifier = Modifier
                .width(3.dp)
                .fillMaxHeight()
                .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.5f))
        )
        Text(
            buildInlineAnnotatedString(parseInline(block.text)),
            modifier = Modifier.padding(8.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
}

@Composable
fun MarkdownHR() {
    androidx.compose.material3.HorizontalDivider(
        modifier = Modifier.padding(vertical = 8.dp),
        thickness = 1.dp,
        color = MaterialTheme.colorScheme.outline.copy(alpha = 0.3f)
    )
}

@Composable
private fun MarkdownTableCell(text: String, width: Dp, header: Boolean) {
    val normalized = remember(text) { normalizeHtmlLineBreaks(text) }
    val modifier = Modifier.width(width).padding(horizontal = 12.dp)
    val style = if (header) {
        MaterialTheme.typography.labelMedium.copy(
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    } else {
        MaterialTheme.typography.bodySmall.copy(
            fontFeatureSettings = "tnum",
            color = MaterialTheme.colorScheme.onSurface,
        )
    }
    // Ordinary labels and numeric columns need neither a native TextView nor a Markdown parser.
    if (normalized.all { it.isLetterOrDigit() || it.isWhitespace() || it in ".,，。%±:：/()-" } && !normalized.contains("://")) {
        Text(normalized, modifier = modifier, style = style)
    } else {
        RichMarkdownRenderer(text = if (header) "**$normalized**" else normalized, modifier = modifier, textStyle = style)
    }
}

@Composable
fun MarkdownTable(block: MarkdownBlock.Table) {
    val scrollState = rememberScrollState()
    val intrinsic = remember(block) { markdownTableColumnWidthsDp(block.header, block.rows) }
    if (intrinsic.isEmpty()) return
    val density = LocalDensity.current
    val shape = RoundedCornerShape(14.dp)

    BoxWithConstraints(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(MaterialTheme.colorScheme.surface)
            .border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.14f), shape)
    ) {
        val viewport = if (constraints.hasBoundedWidth) constraints.maxWidth else 0
        // Allocate whole pixels so fractional densities cannot leave a seam
        // or introduce a one-pixel scroll range on an otherwise fitting table.
        val widths = remember(intrinsic, viewport, density) {
            with(density) {
                val pixels = intrinsic.map { it.dp.roundToPx() }
                val extra = (viewport - pixels.sum()).coerceAtLeast(0)
                pixels.mapIndexed { index, width ->
                    val remainder = if (index < extra % pixels.size) 1 else 0
                    (width + extra / pixels.size + remainder).toDp()
                }
            }
        }
        val tableWidth = widths.fold(0.dp) { total, width -> total + width }
        Column(modifier = Modifier.horizontalScroll(scrollState)) {
            // Header
            Row(
                modifier = Modifier
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.28f))
                    .padding(vertical = 10.dp)
            ) {
                widths.forEachIndexed { col, w ->
                    MarkdownTableCell(block.header.getOrNull(col).orEmpty(), w, header = true)
                }
            }
            androidx.compose.material3.HorizontalDivider(
                modifier = Modifier.width(tableWidth),
                thickness = 0.5.dp,
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.72f)
            )
            // Rows
            block.rows.forEachIndexed { i, row ->
                Row(
                    modifier = Modifier
                        .padding(vertical = 9.dp)
                ) {
                    widths.forEachIndexed { col, w ->
                        MarkdownTableCell(row.getOrNull(col).orEmpty(), w, header = false)
                    }
                }
                if (i < block.rows.lastIndex) {
                    androidx.compose.material3.HorizontalDivider(
                        modifier = Modifier.width(tableWidth),
                        thickness = 0.5.dp,
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f)
                    )
                }
            }
        }
    }
}

// ---- Inline annotated string builder ----

@Composable
fun buildInlineAnnotatedString(inlines: List<MarkdownInline>): AnnotatedString = buildAnnotatedString {
    inlines.forEach { inline ->
        when (inline) {
            is MarkdownInline.Text -> append(inline.content)
            is MarkdownInline.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(inline.content) }
            is MarkdownInline.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(inline.content) }
            is MarkdownInline.Strikethrough -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { append(inline.content) }
            is MarkdownInline.Code -> withStyle(SpanStyle(
                fontFamily = FontFamily.Monospace,
                fontSize = 13.sp,
                background = MaterialTheme.colorScheme.surfaceContainerHighest
            )) { append(inline.content) }
            is MarkdownInline.Link -> {
                val destination = inline.url.trim()
                if (isSafeHttpLinkDestination(destination)) {
                    val linkStyle = SpanStyle(
                        color = MaterialTheme.colorScheme.primary,
                        textDecoration = TextDecoration.Underline,
                    )
                    withLink(LinkAnnotation.Url(destination, TextLinkStyles(style = linkStyle))) {
                        append(referenceLabel(inline.text, destination))
                    }
                } else {
                    append(inline.text)
                }
            }
            is MarkdownInline.SoftBreak -> append("\n")
        }
    }
}
