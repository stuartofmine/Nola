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
import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.material.icons.filled.BrokenImage
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import com.nola.ui.screen.chat.LocalNolaImageLoader
import com.nola.ui.screen.chat.NolaFullscreenImageLightbox
import com.nola.ui.screen.chat.decodeDownsampledBitmap
import com.nola.ui.screen.chat.loadArtifactImageBytes
import com.nola.ui.screen.chat.nolaImageActionLabel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.WrapText
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DarkMode
import androidx.compose.material.icons.filled.LightMode
import androidx.compose.material.icons.filled.OpenInFull
import androidx.compose.material.icons.filled.Remove
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.ui.res.painterResource
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.nola.R
import com.nola.agent.trace.StreamingMarkdownProjectionCache
import com.nola.data.local.CorePresentationPolicy
import com.nola.ui.screen.chat.MessageCopyAction
import com.nola.ui.screen.chat.isExternalAnswerSource
import io.noties.markwon.AbstractMarkwonPlugin
import io.noties.markwon.Markwon
import io.noties.markwon.SoftBreakAddsNewLinePlugin
import io.noties.markwon.core.MarkwonTheme
import io.noties.markwon.ext.latex.JLatexAsyncDrawableSpan
import io.noties.markwon.ext.latex.JLatexMathPlugin
import io.noties.markwon.ext.strikethrough.StrikethroughPlugin
import io.noties.markwon.ext.tasklist.TaskListPlugin
import io.noties.markwon.ext.tables.TablePlugin
import io.noties.markwon.ext.tables.TableTheme
import io.noties.markwon.inlineparser.MarkwonInlineParserPlugin
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Renders markdown text using Compose. Supports:
 * - Headings (# → ######) with sizing/weight
 * - Bold (**text** or __text__), italic (*text* or _text_), strikethrough (~~text~~)
 * - Task lists with checked and unchecked items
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
        splitMermaidSegments(text, enableMermaid = enableMermaid)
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
                is MarkdownSegment.Image -> {
                    MarkdownImageBlock(
                        alt = segment.alt,
                        url = segment.url,
                        modifier = Modifier.fillMaxWidth(),
                    )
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
        // Keep the exact same per-block Column structure and 10.dp spacing both during
        // streaming and after completion so stream end never collapses blocks or jumps vertically.
        if (tail == null) {
            projection.committedBlocks
        } else {
            projection.committedBlocks + tail.copy(markdown = stabilizeStreamingMarkdownTail(tail.markdown))
        }
    }
    // Always keep the same Column + key(segment.id) tree regardless of whether a
    // code block or table has appeared yet, so earlier prose blocks never unmount
    // and lose their measured height mid-stream.
    val readingFont = com.nola.ui.theme.LocalNolaReadingFont.current
    val proseFamily = when (readingFont) {
        com.nola.data.local.datastore.ReadingFontPreference.System -> FontFamily.Default
        com.nola.data.local.datastore.ReadingFontPreference.Serif -> FontFamily.Serif
        com.nola.data.local.datastore.ReadingFontPreference.Mono -> FontFamily.Monospace
    }
    val proseTextStyle = if (replyProse) {
        MaterialTheme.typography.bodyLarge.copy(
            fontFamily = proseFamily,
            fontSize = if (readingFont == com.nola.data.local.datastore.ReadingFontPreference.Mono) 15.5.sp else 17.sp,
            lineHeight = 28.sp,
            letterSpacing = 0.1.sp,
        )
    } else {
        MaterialTheme.typography.bodyLarge
    }
    Column(
        modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(0.dp),
    ) {
        segments.forEachIndexed { index, segment ->
            val prevIsHeading = index > 0 && segments[index - 1].markdown.trimStart().startsWith("#")
            val currIsHeading = segment.markdown.trimStart().startsWith("#")
            val topGap = when {
                index == 0 -> 0.dp
                prevIsHeading -> 6.dp
                currIsHeading -> 20.dp
                else -> 12.dp
            }
            if (topGap > 0.dp) Spacer(Modifier.height(topGap))
            key(segment.id) {
                val structured = remember(segment.markdown) {
                    val source = segment.markdown.trimStart()
                    if (source.startsWith("```") || source.startsWith("~~~") ||
                        hasEstablishedMarkdownTable(source)) {
                        parseSingleStructuredMarkdownBlock(source)
                    } else null
                }
                when (structured) {
                    is MarkdownBlock.CodeBlock -> StreamingStructuredBlockEntrance(enabled = revealAppendedText && streamInProgress) {
                        MarkdownCodeBlock(structured)
                    }
                    is MarkdownBlock.Table -> StreamingStructuredBlockEntrance(enabled = revealAppendedText && streamInProgress) {
                        MarkdownTable(structured)
                    }
                    else -> {
                        val segmentModifier = if (streamInProgress) {
                            Modifier.fillMaxWidth()
                        } else {
                            Modifier.fillMaxWidth().clearAndSetSemantics {
                                this.text = AnnotatedString(segment.markdown)
                            }
                        }
                        RichMarkdownRenderer(
                            text = segment.markdown,
                            textStyle = proseTextStyle,
                            revealAppendedText = revealAppendedText,
                            streamInProgress = streamInProgress,
                            modifier = segmentModifier,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun StreamingStructuredBlockEntrance(
    enabled: Boolean,
    content: @Composable () -> Unit,
) {
    val shouldAnimate = remember { enabled && android.animation.ValueAnimator.areAnimatorsEnabled() }
    if (!shouldAnimate) {
        content()
        return
    }
    val progress = remember { androidx.compose.animation.core.Animatable(0f) }
    LaunchedEffect(Unit) {
        progress.animateTo(
            targetValue = 1f,
            animationSpec = androidx.compose.animation.core.tween(durationMillis = 220, easing = androidx.compose.animation.core.FastOutSlowInEasing),
        )
    }
    Box(
        modifier = Modifier.graphicsLayer {
            val p = progress.value
            alpha = 0.55f + 0.45f * p
            translationY = (1f - p) * 2.5.dp.toPx()
        },
    ) {
        content()
    }
}

private sealed class MarkdownSegment {
    data class Markdown(val text: String) : MarkdownSegment()
    data class Mermaid(val source: String) : MarkdownSegment()
    data class Svg(val source: String) : MarkdownSegment()
    data class Image(val alt: String, val url: String) : MarkdownSegment()
}

private val WHITESPACE_REGEX = Regex("\\s+")
private val STANDALONE_MARKDOWN_IMAGE_REGEX = Regex(
    """^\s*!\[([^\]]*)\]\(\s*(?:<([^>]+)>|([^)\s]+))(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)\s*$"""
)

private fun String.closesFence(marker: String): Boolean =
    startsWith(marker) && all { it == marker.first() }

private fun splitMermaidSegments(markdown: String, enableMermaid: Boolean = true): List<MarkdownSegment> {
    val hasImage = markdown.contains("![")
    val hasDiagram = enableMermaid && (
        markdown.contains("mermaid", ignoreCase = true) ||
            markdown.contains("svg", ignoreCase = true)
        )
    if (!hasImage && !hasDiagram) {
        return listOf(MarkdownSegment.Markdown(markdown))
    }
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
        // Keep diagram and image examples inside an ordinary code fence literal.
        if (fenceMarker.isNotEmpty() && activeFenceKind == null) {
            markdownBuffer.add(line)
            if (trimmed.closesFence(fenceMarker)) fenceMarker = ""
            continue
        }
        if (activeFenceKind != null) {
            if (trimmed.closesFence(fenceMarker)) {
                flushDiagram()
                activeFenceKind = null
                fenceMarker = ""
                fenceOpeningLine = ""
            } else {
                diagramBuffer.add(line)
            }
            continue
        }

        val marker = if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
            trimmed.takeWhile { it == trimmed.first() }
        } else {
            ""
        }
        val language = if (marker.isNotEmpty()) {
            trimmed.removePrefix(marker).trim().split(WHITESPACE_REGEX).firstOrNull().orEmpty()
        } else {
            ""
        }
        if (enableMermaid && marker.isNotEmpty() && (language.equals("mermaid", ignoreCase = true) || language.equals("svg", ignoreCase = true))) {
            flushMarkdown()
            activeFenceKind = language.lowercase()
            fenceMarker = marker
            fenceOpeningLine = line
            diagramBuffer.clear()
        } else if (marker.isEmpty() && hasImage) {
            val imgMatch = STANDALONE_MARKDOWN_IMAGE_REGEX.matchEntire(line)
            if (imgMatch != null) {
                val alt = imgMatch.groupValues[1].trim()
                val url = (imgMatch.groupValues[2].ifBlank { imgMatch.groupValues[3] }).trim()
                if (url.isNotEmpty()) {
                    flushMarkdown()
                    segments.add(MarkdownSegment.Image(alt = alt, url = url))
                    continue
                }
            }
            markdownBuffer.add(line)
        } else {
            fenceMarker = marker
            markdownBuffer.add(line)
        }
    }

    if (activeFenceKind != null) {
        segments.add(MarkdownSegment.Markdown((listOf(fenceOpeningLine) + diagramBuffer).joinToString("\n")))
    }
    flushMarkdown()
    return segments.ifEmpty { listOf(MarkdownSegment.Markdown(markdown)) }
}

@Composable
private fun MarkdownImageBlock(alt: String, url: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val imageLoader = LocalNolaImageLoader.current
    val cacheKey = remember(url) { "md_img|${url.trim()}" }
    var retryNonce by remember(url) { mutableIntStateOf(0) }
    val cachedBitmap = remember(cacheKey, retryNonce) { if (retryNonce == 0) NolaBitmapLruCache.get(cacheKey) else null }
    var loading by remember(url, imageLoader, retryNonce) { mutableStateOf(cachedBitmap == null) }
    var rawBytes by remember(url, imageLoader, retryNonce) { mutableStateOf<ByteArray?>(null) }
    var bitmap by remember(url, imageLoader, retryNonce) { mutableStateOf<Bitmap?>(cachedBitmap) }
    var showLightbox by remember(url) { mutableStateOf(false) }

    LaunchedEffect(url, imageLoader, retryNonce) {
        if (retryNonce == 0) {
            NolaBitmapLruCache.get(cacheKey)?.let { bitmap = it; loading = false; return@LaunchedEffect }
        }
        loading = true
        val bytes = loadArtifactImageBytes(context, url, imageLoader, artifactId = null)
        rawBytes = bytes
        val decoded = bytes?.let { withContext(Dispatchers.IO) { decodeDownsampledBitmap(it) } }
        if (decoded != null) NolaBitmapLruCache.put(cacheKey, decoded)
        bitmap = decoded
        loading = false
    }

    if (showLightbox) {
        bitmap?.let { bmp ->
            NolaFullscreenImageLightbox(
                bitmap = bmp, rawBytes = rawBytes,
                title = alt.ifBlank { url.substringAfterLast('/').substringBefore('?') },
                onDismiss = { showLightbox = false },
            )
        }
    }

    val shape = RoundedCornerShape(10.dp)
    val borderCol = MaterialTheme.colorScheme.outline.copy(alpha = 0.2f)
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        when {
            loading -> Box(
                Modifier.fillMaxWidth().height(140.dp).clip(shape)
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f)).border(0.75.dp, borderCol, shape),
                contentAlignment = Alignment.Center,
            ) { CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp) }
            bitmap != null -> {
                Image(
                    bitmap = bitmap!!.asImageBitmap(), contentDescription = alt.ifBlank { null }, contentScale = ContentScale.Fit,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 320.dp).clip(shape).border(0.75.dp, borderCol, shape)
                        .clickable(role = Role.Button) { showLightbox = true },
                )
                if (alt.isNotBlank()) Text(alt, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            else -> Row(
                modifier = Modifier.fillMaxWidth().clip(shape)
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                    .border(0.75.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.25f), shape)
                    .clickable(role = Role.Button) { retryNonce++ }.padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Filled.BrokenImage, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
                Column(Modifier.weight(1f)) {
                    Text(alt.ifBlank { nolaImageActionLabel("load_failed") }, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (alt.isNotBlank()) Text(nolaImageActionLabel("load_failed"), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f))
                }
            }
        }
    }
}

@Composable
private fun DiagramToolbarChip(
    label: String,
    onClick: () -> Unit,
    style: TextStyle,
    color: Color,
    horizontalPadding: Dp = 8.dp,
    verticalPadding: Dp = 4.dp,
) {
    Box(
        modifier = Modifier
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = horizontalPadding, vertical = verticalPadding),
    ) {
        Text(label, style = style, color = color)
    }
}

@Composable
private fun MermaidToolbar(
    zoom: Float,
    maxZoom: Float,
    onZoomChange: (Float) -> Unit,
    copied: Boolean,
    copyLabel: String,
    copiedLabel: String,
    onCopy: () -> Unit,
    onEndClick: () -> Unit,
    modal: Boolean,
) {
    val contentColor = if (modal) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
    val labelStyle = (if (modal) MaterialTheme.typography.labelMedium else MaterialTheme.typography.labelSmall).tabular
    val vPad = if (modal) 6.dp else 4.dp
    val btnSize = 48.dp
    val iconSize = if (modal) 18.dp else 16.dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = if (modal) 0.6f else 0.45f))
            .padding(horizontal = if (modal) 14.dp else 10.dp, vertical = if (modal) 4.dp else 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text("Mermaid", style = if (modal) MaterialTheme.typography.titleSmall else MaterialTheme.typography.labelSmall, color = contentColor)
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(0.dp),
        ) {
            IconButton(onClick = { onZoomChange((zoom - 0.2f).coerceAtLeast(0.6f)) }, modifier = Modifier.size(btnSize)) {
                Icon(Icons.Filled.Remove, contentDescription = "−", modifier = Modifier.size(iconSize), tint = contentColor)
            }
            DiagramToolbarChip("${(zoom * 100).toInt()}%", { onZoomChange(1.0f) }, labelStyle, contentColor, if (modal) 8.dp else 6.dp, vPad)
            IconButton(onClick = { onZoomChange((zoom + 0.2f).coerceAtMost(maxZoom)) }, modifier = Modifier.size(btnSize)) {
                Icon(Icons.Filled.Add, contentDescription = "+", modifier = Modifier.size(iconSize), tint = contentColor)
            }
            IconButton(onClick = onCopy, modifier = Modifier.size(btnSize)) {
                if (copied) {
                    Icon(Icons.Filled.Check, contentDescription = copiedLabel, modifier = Modifier.size(iconSize), tint = MaterialTheme.colorScheme.primary)
                } else {
                    Icon(painterResource(R.drawable.nola_copy), contentDescription = copyLabel, modifier = Modifier.size(iconSize), tint = contentColor)
                }
            }
            IconButton(onClick = onEndClick, modifier = Modifier.size(btnSize)) {
                Icon(
                    imageVector = if (modal) Icons.Filled.Close else Icons.Filled.OpenInFull,
                    contentDescription = stringResource(if (modal) R.string.common_close else R.string.common_expand),
                    modifier = Modifier.size(iconSize),
                    tint = contentColor,
                )
            }
        }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Suppress("DEPRECATION")
private fun createSandboxedDiagramWebView(
    context: Context,
    javaScriptEnabled: Boolean,
    builtInZoomControls: Boolean,
    useWideViewPort: Boolean,
    configure: WebView.() -> Unit = {},
): WebView = WebView(context).apply {
    setBackgroundColor(android.graphics.Color.TRANSPARENT)
    webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView?, request: android.webkit.WebResourceRequest?): Boolean = true
        @Deprecated("Deprecated in Java")
        override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean = true
    }
    settings.javaScriptEnabled = javaScriptEnabled
    settings.domStorageEnabled = false
    settings.allowFileAccess = false
    settings.allowContentAccess = false
    settings.allowFileAccessFromFileURLs = false
    settings.allowUniversalAccessFromFileURLs = false
    settings.useWideViewPort = useWideViewPort
    settings.builtInZoomControls = builtInZoomControls
    settings.displayZoomControls = false
    configure()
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
        val copyLabel = stringResource(R.string.chat_message_action_copy)
        val copiedLabel = stringResource(R.string.chat_message_copied)
        val shape = RoundedCornerShape(NolaRadius.md)
        val copySource = {
            clipboard.setText(AnnotatedString(source))
            copied = true
        }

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
            MermaidToolbar(
                zoom = zoom, maxZoom = 2.4f, onZoomChange = { zoom = it },
                copied = copied, copyLabel = copyLabel, copiedLabel = copiedLabel, onCopy = copySource,
                onEndClick = { isExpanded = true }, modal = false,
            )
            AndroidView(
                modifier = Modifier.fillMaxWidth().height(diagramHeight).heightIn(min = 200.dp, max = 560.dp),
                factory = { context ->
                    createSandboxedDiagramWebView(context, javaScriptEnabled = true, builtInZoomControls = false, useWideViewPort = true) {
                        isVerticalScrollBarEnabled = true
                        isHorizontalScrollBarEnabled = true
                        overScrollMode = WebView.OVER_SCROLL_NEVER
                        settings.cacheMode = WebSettings.LOAD_DEFAULT
                        settings.loadWithOverviewMode = false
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
                        "text/html", "UTF-8", null,
                    )
                }
            )
        }

        if (isExpanded) {
            Dialog(onDismissRequest = { isExpanded = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
                var modalZoom by remember { mutableStateOf(1.0f) }
                var modalWebView by remember { mutableStateOf<WebView?>(null) }
                LaunchedEffect(modalZoom) {
                    modalWebView?.evaluateJavascript("window.__setZoom && window.__setZoom($modalZoom);", null)
                }
                Column(modifier = Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
                    MermaidToolbar(
                        zoom = modalZoom, maxZoom = 2.6f, onZoomChange = { modalZoom = it },
                        copied = copied, copyLabel = copyLabel, copiedLabel = copiedLabel, onCopy = copySource,
                        onEndClick = { isExpanded = false }, modal = true,
                    )
                    AndroidView(
                        modifier = Modifier.fillMaxSize(),
                        factory = { context ->
                            createSandboxedDiagramWebView(context, javaScriptEnabled = true, builtInZoomControls = true, useWideViewPort = true) {
                                modalWebView = this
                                loadDataWithBaseURL(
                                    "file:///android_asset/vendor/mermaid/",
                                    mermaidHtml(source, mermaidTheme, textColor, interactiveViewport = true),
                                    "text/html", "UTF-8", null,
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

private val MERMAID_STYLE_LINE_REGEX = Regex("""^\s*(classDef|style|linkStyle|class)\s+""", RegexOption.IGNORE_CASE)

private fun stripMermaidHardcodedStyles(source: String): String =
    source.lines()
        .filterNot { MERMAID_STYLE_LINE_REGEX.containsMatchIn(it) }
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

private val SVG_XML_DECL_REGEX = Regex("""<\?xml[\s\S]*?\?>""", RegexOption.IGNORE_CASE)
private val SVG_DOCTYPE_REGEX = Regex("""<!DOCTYPE[\s\S]*?>""", RegexOption.IGNORE_CASE)
private val SVG_COMMENT_REGEX = Regex("""<!--[\s\S]*?-->""")
private val SVG_OPEN_TAG_REGEX = Regex("""<svg\b""", RegexOption.IGNORE_CASE)
private val SVG_CLOSE_TAG_REGEX = Regex("""</svg\s*>""", RegexOption.IGNORE_CASE)

internal fun sanitizeInlineSvg(raw: String): SanitizedSvg? {
    if (raw.isEmpty() || raw.length > 512_000) return null
    val cleaned0 = raw
        .replace(SVG_XML_DECL_REGEX, "")
        .replace(SVG_DOCTYPE_REGEX, "")
        .replace(SVG_COMMENT_REGEX, "")
        .trim()
    val startMatch = SVG_OPEN_TAG_REGEX.find(cleaned0) ?: return null
    val endMatch = SVG_CLOSE_TAG_REGEX.find(cleaned0, startMatch.range.first) ?: return null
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
        svg = svg.replaceFirst(SVG_OPEN_TAG_REGEX, """<svg xmlns="http://www.w3.org/2000/svg"""")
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
    var isExpanded by remember(source) { mutableStateOf(false) }
    var copied by remember(source) { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    val copyLabel = stringResource(R.string.chat_message_action_copy)
    val copiedLabel = stringResource(R.string.chat_message_copied)
    LaunchedEffect(copied) {
        if (copied) {
            kotlinx.coroutines.delay(1500)
            copied = false
        }
    }
    val copySource = {
        clipboard.setText(AnnotatedString(source))
        copied = true
    }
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
                .padding(horizontal = 10.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(
                text = "SVG",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(0.dp)) {
                IconButton(onClick = { backdropOverride = !dark }, modifier = Modifier.size(48.dp)) {
                    Icon(
                        imageVector = if (dark) Icons.Filled.LightMode else Icons.Filled.DarkMode,
                        contentDescription = stringResource(if (dark) R.string.appearance_light else R.string.appearance_dark),
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(onClick = copySource, modifier = Modifier.size(48.dp)) {
                    if (copied) {
                        Icon(Icons.Filled.Check, contentDescription = copiedLabel, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
                    } else {
                        Icon(painterResource(R.drawable.nola_copy), contentDescription = copyLabel, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                IconButton(onClick = { isExpanded = true }, modifier = Modifier.size(48.dp)) {
                    Icon(Icons.Filled.OpenInFull, contentDescription = stringResource(R.string.common_expand), modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        AndroidView(
            modifier = Modifier.fillMaxWidth().height(boundedHeight),
            factory = { context ->
                createSandboxedDiagramWebView(context, javaScriptEnabled = false, builtInZoomControls = true, useWideViewPort = false)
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

    if (isExpanded) {
        Dialog(onDismissRequest = { isExpanded = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            Column(modifier = Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f))
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("SVG", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurface)
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        IconButton(onClick = { backdropOverride = !dark }, modifier = Modifier.size(44.dp)) {
                            Icon(
                                imageVector = if (dark) Icons.Filled.LightMode else Icons.Filled.DarkMode,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                                tint = MaterialTheme.colorScheme.onSurface,
                            )
                        }
                        IconButton(onClick = copySource, modifier = Modifier.size(44.dp)) {
                            if (copied) {
                                Icon(Icons.Filled.Check, contentDescription = copiedLabel, modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                            } else {
                                Icon(painterResource(R.drawable.nola_copy), contentDescription = copyLabel, modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
                            }
                        }
                        IconButton(onClick = { isExpanded = false }, modifier = Modifier.size(44.dp)) {
                            Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.common_close), modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
                        }
                    }
                }
                AndroidView(
                    modifier = Modifier.fillMaxSize(),
                    factory = { context ->
                        createSandboxedDiagramWebView(context, javaScriptEnabled = false, builtInZoomControls = true, useWideViewPort = false)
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
                        val opened = isSafeHttpLinkDestination(link) && runCatching {
                            val intent = android.content.Intent(
                                android.content.Intent.ACTION_VIEW,
                                android.net.Uri.parse(link),
                            ).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
                            viewContext.startActivity(intent)
                        }.isSuccess
                        if (!opened) {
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
                                    paint.isUnderlineText = false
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
                        .codeTextSize(kotlin.math.round(key.bodyTextSizePx * 0.865f).toInt())
                        .codeBackgroundColor(key.codeBackgroundColor)
                        .codeBlockBackgroundColor(key.codeBackgroundColor)
                        .headingBreakHeight(0)
                        .headingBreakColor(key.outlineColor)
                        .headingTextSizeMultipliers(
                            floatArrayOf(1.42f, 1.25f, 1.12f, 1.02f, 1.0f, 1.0f)
                        )
                        .thematicBreakColor(key.outlineColor)
                }
            })
            .usePlugin(TablePlugin.create(tableTheme))
            .usePlugin(StrikethroughPlugin.create())
            .usePlugin(TaskListPlugin.create(context))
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

private data class MarkdownRenderKey(
    val normalizedText: String,
    val themeKey: MarkwonThemeKey,
    val streamingFormula: Boolean,
    val typeface: android.graphics.Typeface,
)

@Composable
private fun RichMarkdownRenderer(
    text: String,
    modifier: Modifier = Modifier,
    revealAppendedText: Boolean = false,
    streamInProgress: Boolean = revealAppendedText,
    textStyle: androidx.compose.ui.text.TextStyle = MaterialTheme.typography.bodyLarge,
) {
    val context = LocalContext.current
    val cs = MaterialTheme.colorScheme
    val textColor = cs.onSurface.toArgb()
    val linkColor = (if (cs.background.luminance() < 0.5f) Color(0xFF7BB3F0) else Color(0xFF2F639D)).toArgb()
    val secondaryTextColor = cs.onSurfaceVariant.toArgb()
    val outlineColor = cs.outline.copy(alpha = 0.62f).toArgb()
    val codeBackgroundColor = cs.surfaceVariant.copy(alpha = 0.48f).toArgb()
    val tableOddRowColor = cs.surfaceVariant.copy(alpha = 0.12f).toArgb()
    val tableEvenRowColor = cs.surfaceVariant.copy(alpha = 0.04f).toArgb()
    val tableHeaderColor = cs.primary.copy(alpha = 0.10f).toArgb()
    val density = LocalDensity.current
    var measuredContentHeightPx by remember { mutableIntStateOf(0) }
    var enlarged by remember(textColor, density, text) { mutableStateOf<FormulaPreview?>(null) }
    enlarged?.let { FormulaViewer(it) { enlarged = null } }
    val normalizedText = remember(text, streamInProgress) { normalizeLatexForMarkwon(text, streaming = streamInProgress) }
    // JLaTeXMath takes physical pixels. Match the exact font conversion used by the TextView.
    val bodyTextSizePx = with(density) { textStyle.fontSize.toPx() }
    val displayDensity = density.density
    val markwonThemeKey = remember(
        displayDensity, bodyTextSizePx, textColor, linkColor, secondaryTextColor,
        outlineColor, codeBackgroundColor, tableOddRowColor, tableEvenRowColor, tableHeaderColor,
    ) {
        MarkwonThemeKey(
            bodyTextSizePx = bodyTextSizePx, density = displayDensity, textColor = textColor, linkColor = linkColor,
            secondaryTextColor = secondaryTextColor, outlineColor = outlineColor, codeBackgroundColor = codeBackgroundColor,
            tableOddRowColor = tableOddRowColor, tableEvenRowColor = tableEvenRowColor, tableHeaderColor = tableHeaderColor,
        )
    }
    val markwon = remember(context.applicationContext ?: context, markwonThemeKey) { MarkwonCache.getOrCreate(context, markwonThemeKey) }
    val resolvedTypeface = when (textStyle.fontFamily) {
        FontFamily.Serif -> android.graphics.Typeface.SERIF
        FontFamily.Monospace -> android.graphics.Typeface.MONOSPACE
        else -> android.graphics.Typeface.DEFAULT
    }
    val renderKey = remember(normalizedText, markwonThemeKey, streamInProgress, resolvedTypeface) {
        MarkdownRenderKey(
            normalizedText = normalizedText,
            themeKey = markwonThemeKey,
            streamingFormula = streamInProgress && (normalizedText.contains('$') || normalizedText.contains("\\(") || normalizedText.contains("\\[")),
            typeface = resolvedTypeface,
        )
    }
    val bodyLineHeightPx = with(density) { textStyle.lineHeight.toPx() }
    val measuredHeightModifier = if (measuredContentHeightPx > 0) Modifier.heightIn(min = with(density) { measuredContentHeightPx.toDp() }) else Modifier
    AndroidView(
        modifier = modifier.fillMaxWidth().then(measuredHeightModifier),
        factory = { viewContext ->
            MeasuredMarkdownTextView(viewContext).apply {
                layoutParams = android.view.ViewGroup.LayoutParams(
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT, android.view.ViewGroup.LayoutParams.WRAP_CONTENT,
                )
                typeface = resolvedTypeface
                setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, bodyTextSizePx)
                setTextColor(textColor)
                setLinkTextColor(linkColor)
                includeFontPadding = false
                breakStrategy = android.text.Layout.BREAK_STRATEGY_HIGH_QUALITY
                hyphenationFrequency = android.text.Layout.HYPHENATION_FREQUENCY_NONE
                if (textStyle.letterSpacing.isSp && textStyle.fontSize.value > 0f) {
                    letterSpacing = textStyle.letterSpacing.value / textStyle.fontSize.value
                }
                maxLines = Int.MAX_VALUE
                ellipsize = null
                setHorizontallyScrolling(false)
                isVerticalScrollBarEnabled = false
                setLineSpacing((bodyLineHeightPx - paint.fontSpacing).coerceAtLeast(0f), 1f)
                setTextIsSelectable(!streamInProgress)
            }
        },
        onReset = { it.resetForReuse() },
        update = { textView ->
            textView.onContentHeightChanged = { h -> if (h > 0 && h != measuredContentHeightPx) measuredContentHeightPx = h }
            if (textView.isTextSelectable != !streamInProgress) textView.setTextIsSelectable(!streamInProgress)
            textView.onFormulaClick = { enlarged = it }
            textView.applyTypographyIfNeeded(bodyTextSizePx, bodyLineHeightPx, textColor, linkColor, resolvedTypeface)
            textView.renderMarkdown(markwon, normalizedText, renderKey, revealAppendedText, streamInProgress)
        },
    )
}

private val StaticMarkdownSpannedCache = android.util.LruCache<String, android.text.Spanned>(384)

private class MeasuredMarkdownTextView(
    context: Context,
) : TextView(context) {
    var onContentHeightChanged: ((Int) -> Unit)? = null
    private var appliedTextSizePx = Float.NaN
    private var appliedLineHeightPx = Float.NaN
    private var appliedTextColor = Int.MIN_VALUE
    private var appliedLinkColor = Int.MIN_VALUE
    private var appliedTypeface: android.graphics.Typeface? = null

    fun applyTypographyIfNeeded(
        textSizePx: Float,
        lineHeightPx: Float,
        textColor: Int,
        linkColor: Int,
        typeface: android.graphics.Typeface,
    ) {
        var metricsChanged = false
        if (appliedTypeface != typeface) {
            appliedTypeface = typeface
            this.typeface = typeface
            metricsChanged = true
        }
        if (appliedTextSizePx != textSizePx || appliedLineHeightPx != lineHeightPx || metricsChanged) {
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
            onContentHeightChanged?.invoke(height)
        }
    }

    fun resetForReuse() {
        removeCallbacks(inkFrame)
        removeCallbacks(notifyContentHeightRunnable)
        ink.clear()
        currentRenderKey = null
        currentRenderer = null
        reportedContentHeight = 0
        pendingContentHeight = 0
        acceptedText = ""
        streamWasInProgress = false
        completedAt = null
        onFormulaClick = null
        onContentHeightChanged = null
        pressedLinkSpan = null
        text = ""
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
            paint.baselineShift += (remaining * 1.8f * resources.displayMetrics.density).roundToInt()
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
        val cacheKey = if (!streamInProgress) "${System.identityHashCode(markwon)}:$markdown" else null
        val cachedParsed = cacheKey?.let { StaticMarkdownSpannedCache.get(it) }
        val parsed = cachedParsed ?: markwon.toMarkdown(delimitBareWebURLs(markdown))
        val formulas = if (cachedParsed != null) emptyArray() else parsed.getSpans(0, parsed.length, JLatexAsyncDrawableSpan::class.java)
        if (cachedParsed == null && cacheKey != null && formulas.isEmpty()) {
            StaticMarkdownSpannedCache.put(cacheKey, parsed)
        }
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
        val maxPrefix = min(acceptedText.length, next.length)
        var commonPrefix = 0
        while (commonPrefix < maxPrefix && acceptedText[commonPrefix] == next[commonPrefix]) {
            commonPrefix++
        }
        if (commonPrefix > 0 && commonPrefix < next.length && Character.isLowSurrogate(next[commonPrefix])) {
            commonPrefix--
        }
        val canRevealAppend = revealAppendedText &&
            (streamInProgress || acceptedText.isNotEmpty()) &&
            android.animation.ValueAnimator.areAnimatorsEnabled() &&
            next.length > commonPrefix &&
            commonPrefix >= (acceptedText.length - 12).coerceAtLeast(0)
        if (canRevealAppend) {
            ink.removeAll { remaining(it, now) <= 0f || it.start >= commonPrefix }
            for (idx in ink.indices) {
                val seg = ink[idx]
                if (seg.end > commonPrefix) {
                    ink[idx] = seg.copy(end = commonPrefix)
                }
            }
            ink.removeAll { it.end <= it.start }
            val start = commonPrefix
            val precedingTime = ink.lastOrNull()?.time
            val boundaries = android.icu.text.BreakIterator.getCharacterInstance(java.util.Locale.ROOT)
            boundaries.setText(next)
            // A combining mark / ZWJ continuation can extend the previous delta's
            // last grapheme. Settle that cluster instead of splitting its shaping.
            var index = if (start == 0 || boundaries.isBoundary(start)) start else {
                ink.clear()
                boundaries.following(start)
            }
            val ranges = mutableListOf<Pair<Int, Int>>()
            while (index in 0 until next.length) {
                var end = index
                repeat(2) {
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

private val LATEX_TEXT_CMD_REGEX = Regex("""\\(?:text|textrm|mathrm|textbf|operatorname|mbox)\{([^{}]*)\}""")
private val LATEX_SUBSCRIPT_REGEX = Regex("""_\{([^{}]+)\}""")
private val LATEX_SUPERSCRIPT_REGEX = Regex("""\^\{([^{}]+)\}""")
private val MULTI_SPACE_REGEX = Regex("""\s{2,}""")

internal fun renderCjkLatexReadableFallback(latex: String): String {
    var out = latex.trim()
    // Unwrap common text/roman commands while preserving inner CJK text cleanly
    repeat(3) {
        out = LATEX_TEXT_CMD_REGEX.replace(out) { it.groupValues[1] }
    }
    // Convert subscript/superscript braces to readable inline typography
    out = LATEX_SUBSCRIPT_REGEX.replace(out) { "_${it.groupValues[1]}" }
    out = LATEX_SUPERSCRIPT_REGEX.replace(out) { "^${it.groupValues[1]}" }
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
    return out.replace("{", "").replace("}", "").replace(MULTI_SPACE_REGEX, " ").trim()
}

private val SHELL_VAR_PATH_PREFIX_REGEX =
    Regex("""^(?:\{[A-Za-z_][A-Za-z0-9_]*\}|[A-Za-z_][A-Za-z0-9_]*)(?:[/\\:.-][A-Za-z0-9_./:~-]*[/\\:.-]|[/\\:.-])$""")
private val SHELL_ENV_IDENT_REGEX = Regex("""^[A-Z_][A-Z0-9_]{1,}$""")
private val CURRENCY_BODY_REGEX =
    Regex("""^\d[\d,]*(?:\.\d+)?(?:/[A-Za-z]+|\s*(?:USD|EUR|GBP|CNY|JPY|CAD|AUD|k|K|M|B|m|b)\b)?[,;:/-]$""")

private val HTML_LINE_BREAK_REGEX = Regex("""<br\s*/?>""", RegexOption.IGNORE_CASE)

private fun skipBacktickSpan(source: String, start: Int, stopAtBlankLine: Boolean = false): Int {
    var run = 1
    while (start + run < source.length && source[start + run] == '`') run++
    var k = start + run
    while (k < source.length) {
        if (stopAtBlankLine && source[k] == '\n' && k + 1 < source.length && source[k + 1] == '\n') return start + run
        if (source[k] == '`') {
            var closeRun = 1
            while (k + closeRun < source.length && source[k + closeRun] == '`') closeRun++
            if (closeRun == run) return k + closeRun
            k += closeRun
        } else k++
    }
    return start + run
}

internal fun normalizeHtmlLineBreaks(text: String): String {
    if (!text.contains('<')) return text
    val builder = StringBuilder(text.length)
    var i = 0
    var openFenceChar: Char? = null
    var openFenceLen = 0
    while (i < text.length) {
        if (i == 0 || text[i - 1] == '\n') {
            var pos = i
            while (pos < text.length && (text[pos] == ' ' || text[pos] == '\t')) pos++
            val ch = text.getOrNull(pos)
            if (ch == '`' || ch == '~') {
                var fenceEnd = pos
                while (fenceEnd < text.length && text[fenceEnd] == ch) fenceEnd++
                val fenceLen = fenceEnd - pos
                if (fenceLen >= 3) {
                    val lineEnd = text.indexOf('\n', fenceEnd).let { if (it < 0) text.length else it }
                    val rest = text.substring(fenceEnd, lineEnd)
                    val copyEnd = if (lineEnd < text.length) lineEnd + 1 else lineEnd
                    if (openFenceChar == null && (ch == '~' || !rest.contains('`'))) {
                        openFenceChar = ch; openFenceLen = fenceLen
                        builder.append(text, i, copyEnd); i = copyEnd; continue
                    } else if (ch == openFenceChar && fenceLen >= openFenceLen && rest.isBlank()) {
                        openFenceChar = null; openFenceLen = 0
                        builder.append(text, i, copyEnd); i = copyEnd; continue
                    }
                }
            }
            if (openFenceChar != null) {
                val lineEnd = text.indexOf('\n', i).let { if (it < 0) text.length else it + 1 }
                builder.append(text, i, lineEnd); i = lineEnd; continue
            }
        }
        if (openFenceChar == null && text[i] == '`') {
            val end = skipBacktickSpan(text, i, stopAtBlankLine = true)
            builder.append(text, i, end); i = end; continue
        }
        if (openFenceChar == null && text[i] == '<') {
            val match = HTML_LINE_BREAK_REGEX.matchAt(text, i)
            if (match != null) { builder.append('\n'); i = match.range.last + 1; continue }
        }
        builder.append(text[i++])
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
            previewLabel != null -> builder.append(if (body.length <= 48 && body.none { it in "\\{}\n" }) body else previewLabel)
            containsCjkInLatex(body) -> builder.append(renderCjkLatexReadableFallback(body))
            else -> builder.append("$$").append(body).append("$$")
        }
    }
    fun pending(start: Int): Boolean = (streaming || previewLabel != null) &&
        source.length - start <= 512 && source.indexOf("\n\n", start) < 0
    fun finishPending(): String = builder.append(previewLabel ?: "…").toString()

    var i = 0
    var inFence = false
    while (i < source.length) {
        if (source.startsWith("```", i) || source.startsWith("~~~", i)) {
            inFence = !inFence; builder.append(source, i, i + 3); i += 3; continue
        }
        if (!inFence && source[i] == '`') {
            val end = skipBacktickSpan(source, i, stopAtBlankLine = true)
            builder.append(source, i, end); i = end; continue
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
                appendFormula(source.substring(i + 2, close)); i = close + 2; continue
            }
            if (close < 0 && newline < 0 && pending(i)) return finishPending()
        }
        if (!inFence && source[i] == '$' && (i == 0 || source[i - 1] != '\\') &&
            !source.startsWith("$$", i) && i + 1 < source.length && !source[i + 1].isWhitespace()
        ) {
            val close = findClosingSingleDollar(source, i + 1)
            if (close > i + 1) {
                val body = source.substring(i + 1, close)
                if (!isLikelyNonMathDollarSpan(source, i, close, body)) {
                    appendFormula(body); i = close + 1; continue
                }
            } else if (close < 0 && pending(i) && source[i + 1] == '\\' && source.indexOf('\n', i) < 0) {
                return finishPending()
            }
        }
        builder.append(source[i++])
    }
    return builder.toString()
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
    // Closed-fence Mermaid/SVG blocks render during streaming while unclosed fences
    // remain markdown code text until closed.
    MarkdownRenderer(
        text = text,
        modifier = modifier.semantics { streamingMarkdownPresentedText = text },
        replyProse = true,
        revealAppendedText = hasStreamed || isStreaming,
        streamInProgress = isStreaming,
        enableMermaid = true,
    )
}

private val TRAILING_BARE_HEADING_REGEX = Regex("""(?:\r?\n|^)[ \t]{0,3}#{1,6}[ \t]*$""")
private val INCOMPLETE_TRAILING_LINK_REGEX = Regex("""(?<!!)\[([^\]\n]+)\]\([^)\n]*$""")
private val HORIZONTAL_RULE_LINE_REGEX = Regex("""^[ \t]*(?:\*{3,}|_{3,}|-{3,})[ \t]*$""")

private data class OpenInlineMarker(
    val token: String,
    val startIndex: Int,
)

internal fun stabilizeStreamingMarkdownTail(source: String): String {
    if (source.isEmpty()) return source

    // 1. Track fenced code blocks (``` / ~~~). If a fence is still open at the end of the tail,
    // auto-close it without touching inline syntax inside the code block.
    var openFence: Char? = null
    var openFenceCount = 0
    var tailStart = 0
    var pos = 0
    while (pos < source.length) {
        val newline = source.indexOf('\n', pos)
        val lineEnd = if (newline < 0) source.length else newline + 1
        val line = source.substring(pos, if (newline < 0) source.length else newline)
        val trimmed = line.trimStart()
        val markerChar = trimmed.firstOrNull()?.takeIf { it == '`' || it == '~' }
        val markerCount = markerChar?.let { ch -> trimmed.takeWhile { it == ch }.length } ?: 0
        if (openFence == null) {
            if (markerChar != null && markerCount >= 3) {
                openFence = markerChar
                openFenceCount = markerCount
            }
        } else if (
            markerChar == openFence &&
            markerCount >= openFenceCount &&
            trimmed.drop(markerCount).isBlank()
        ) {
            openFence = null
            openFenceCount = 0
            tailStart = lineEnd
        }
        pos = lineEnd
    }
    if (openFence != null) {
        val closeFence = openFence.toString().repeat(openFenceCount)
        return if (source.endsWith('\n')) "$source$closeFence" else "$source\n$closeFence"
    }

    val prefix = source.substring(0, tailStart)
    var tail = source.substring(tailStart)
    if (tail.isEmpty()) return source

    // 2. Strip trailing bare heading openers with no content yet (e.g. "\n###" or "## ").
    val bareHeadingMatch = TRAILING_BARE_HEADING_REGEX.find(tail)
    if (bareHeadingMatch != null) {
        tail = tail.substring(0, bareHeadingMatch.range.first)
        if (tail.isEmpty()) return prefix
    }

    // 3. Replace incomplete trailing Markdown links `[label](https://...` with `label`
    // when outside inline backtick spans.
    if (!isInsideInlineCodeAtEnd(tail)) {
        val linkMatch = INCOMPLETE_TRAILING_LINK_REGEX.find(tail)
        if (linkMatch != null) {
            tail = tail.substring(0, linkMatch.range.first) + linkMatch.groupValues[1]
        }
    }

    // 4. Scan inline code and emphasis markers in a single pass, ignoring emphasis inside
    // inline backtick spans. Strip dangling trailing openers with no content yet, and close
    // genuinely open spans that already have content.
    var inInlineCode = false
    var inlineCodeTickCount = 0
    var inlineCodeStartIndex = -1
    val emphasisStack = ArrayDeque<OpenInlineMarker>()

    var i = 0
    var atLineStart = true
    while (i < tail.length) {
        val c = tail[i]
        if (c == '\n') {
            atLineStart = true
            i++
            continue
        }
        if (atLineStart && !inInlineCode) {
            val lineEnd = tail.indexOf('\n', i).let { if (it < 0) tail.length else it }
            val lineSlice = tail.substring(i, lineEnd)
            if (HORIZONTAL_RULE_LINE_REGEX.matches(lineSlice)) {
                i = lineEnd
                atLineStart = false
                continue
            }
            // Skip leading indentation and unordered list bullets (* , - , + )
            var scan = i
            while (scan < lineEnd && (tail[scan] == ' ' || tail[scan] == '\t')) scan++
            if (scan < lineEnd && (tail[scan] == '*' || tail[scan] == '-' || tail[scan] == '+') &&
                scan + 1 < lineEnd && (tail[scan + 1] == ' ' || tail[scan + 1] == '\t')
            ) {
                i = scan + 2
                atLineStart = false
                continue
            }
            atLineStart = false
        }

        if (c == '\\' && !inInlineCode && i + 1 < tail.length) {
            i += 2
            continue
        }

        if (c == '`') {
            var tickCount = 0
            while (i + tickCount < tail.length && tail[i + tickCount] == '`') tickCount++
            if (!inInlineCode) {
                inInlineCode = true
                inlineCodeTickCount = tickCount
                inlineCodeStartIndex = i
            } else if (tickCount == inlineCodeTickCount) {
                inInlineCode = false
                inlineCodeTickCount = 0
                inlineCodeStartIndex = -1
            }
            i += tickCount
            continue
        }

        if (inInlineCode) {
            i++
            continue
        }

        // Two-character emphasis / strikethrough markers: **, __, ~~
        if (i + 1 < tail.length && ((c == '*' && tail[i + 1] == '*') ||
                (c == '_' && tail[i + 1] == '_') ||
                (c == '~' && tail[i + 1] == '~'))
        ) {
            val token = tail.substring(i, i + 2)
            val openIdx = emphasisStack.indexOfLast { it.token == token }
            if (openIdx >= 0) {
                while (emphasisStack.size > openIdx) emphasisStack.removeLast()
            } else {
                emphasisStack.addLast(OpenInlineMarker(token, i))
            }
            i += 2
            continue
        }

        // Single-character emphasis markers: *, _
        if (c == '*' || c == '_') {
            val token = c.toString()
            val prev = if (i > 0) tail[i - 1] else null
            val next = if (i + 1 < tail.length) tail[i + 1] else null
            val isIntraWordUnderscore = c == '_' &&
                prev != null && prev.isLetterOrDigit() &&
                next != null && next.isLetterOrDigit()
            if (!isIntraWordUnderscore) {
                val openIdx = emphasisStack.indexOfLast { it.token == token }
                if (openIdx >= 0) {
                    val canClose = !(c == '_' && next != null && next.isLetterOrDigit()) &&
                        !(prev != null && prev.isWhitespace())
                    if (canClose) {
                        while (emphasisStack.size > openIdx) emphasisStack.removeLast()
                    }
                } else {
                    val canOpen = (next == null || !next.isWhitespace()) &&
                        !(c == '_' && prev != null && prev.isLetterOrDigit())
                    if (canOpen) {
                        emphasisStack.addLast(OpenInlineMarker(token, i))
                    }
                }
            }
            i++
            continue
        }

        i++
    }

    val result = StringBuilder(tail)
    if (inInlineCode && inlineCodeStartIndex >= 0) {
        if (inlineCodeStartIndex + inlineCodeTickCount == result.length) {
            result.delete(inlineCodeStartIndex, result.length)
        } else {
            repeat(inlineCodeTickCount) { result.append('`') }
        }
    }

    while (emphasisStack.isNotEmpty()) {
        val marker = emphasisStack.removeLast()
        if (marker.startIndex + marker.token.length == result.length) {
            result.delete(marker.startIndex, result.length)
        } else {
            result.append(marker.token)
        }
    }

    return prefix + result.toString()
}

private fun isInsideInlineCodeAtEnd(source: String): Boolean {
    var inCode = false
    var tickCount = 0
    var i = 0
    while (i < source.length) {
        val c = source[i]
        if (c == '\\' && !inCode && i + 1 < source.length) {
            i += 2
            continue
        }
        if (c == '`') {
            var count = 0
            while (i + count < source.length && source[i + count] == '`') count++
            if (!inCode) {
                inCode = true
                tickCount = count
            } else if (count == tickCount) {
                inCode = false
                tickCount = 0
            }
            i += count
            continue
        }
        i++
    }
    return inCode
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

private fun hasEstablishedMarkdownTable(source: String): Boolean {
    if (!source.contains('|') || !source.contains("---")) return false
    var prevHasPipe = false
    var lineStart = 0
    val len = source.length
    while (lineStart <= len) {
        val nl = source.indexOf('\n', lineStart)
        val lineEnd = if (nl == -1) len else nl
        val trimmedEnd = if (lineEnd > lineStart && source[lineEnd - 1] == '\r') lineEnd - 1 else lineEnd
        val hasPipe = (lineStart until trimmedEnd).any { source[it] == '|' }
        if (prevHasPipe && hasPipe && isMarkdownTableDivider(source.substring(lineStart, trimmedEnd))) return true
        prevHasPipe = hasPipe
        if (nl == -1) break
        lineStart = nl + 1
    }
    return false
}

internal fun isMarkdownTableDivider(line: String): Boolean {
    if (!line.contains('|')) return false
    val cells = splitMarkdownTableRow(line)
    return cells.isNotEmpty() && cells.all { cell ->
        val core = cell.trim().trim(':')
        core.length >= 3 && core.all { it == '-' }
    }
}

// ---- Block types ----

sealed class MarkdownBlock {
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock()
    data class Table(val header: List<String>, val rows: List<List<String>>) : MarkdownBlock()
}

private fun parseSingleStructuredMarkdownBlock(text: String): MarkdownBlock? {
    val lines = text.lines()
    var i = 0
    while (i < lines.size && lines[i].isBlank()) i++
    if (i >= lines.size) return null
    val line = lines[i].trimEnd()
    val block: MarkdownBlock = when {
        line.startsWith("```") || line.startsWith("~~~") -> {
            val fence = line.takeWhile { it == line.first() }
            val lang = line.removePrefix(fence).trim()
            val codeLines = mutableListOf<String>()
            i++
            while (i < lines.size && !lines[i].trim().closesFence(fence)) {
                codeLines.add(lines[i])
                i++
            }
            if (i < lines.size) i++
            MarkdownBlock.CodeBlock(lang.ifEmpty { null }, codeLines.joinToString("\n"))
        }
        (line.startsWith("|") && line.endsWith("|")) ||
            (line.contains('|') && i + 1 < lines.size && isMarkdownTableDivider(lines[i + 1])) -> {
            val header = splitMarkdownTableRow(line).map(::normalizeHtmlLineBreaks)
            i++
            if (i < lines.size && isMarkdownTableDivider(lines[i])) i++
            val rows = mutableListOf<List<String>>()
            while (i < lines.size && lines[i].isNotBlank() && lines[i].contains('|')) {
                rows.add(splitMarkdownTableRow(lines[i]).map(::normalizeHtmlLineBreaks))
                i++
            }
            MarkdownBlock.Table(header, rows)
        }
        else -> return null
    }
    while (i < lines.size) {
        if (lines[i].isNotBlank()) return null
        i++
    }
    return block
}

// ---- Renderers ----

@Composable
fun MarkdownCodeBlock(block: MarkdownBlock.CodeBlock) {
    BoxWithConstraints(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f))
            .border(0.5.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.16f), RoundedCornerShape(12.dp)),
    ) {
        val narrow = maxWidth < 600.dp
        var wrap by remember(narrow) { mutableStateOf(narrow) }
        val horizontal = rememberScrollState()
        Column {
            Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.62f)).padding(horizontal = 12.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(block.language ?: stringResource(R.string.markdown_code_block_default_label), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                IconToggleButton(
                    checked = wrap, onCheckedChange = { wrap = it }, modifier = Modifier.size(48.dp).testTag("chat.code.wrap"),
                    colors = androidx.compose.material3.IconButtonDefaults.iconToggleButtonColors(
                        checkedContainerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.09f), checkedContentColor = MaterialTheme.colorScheme.onSurface),
                ) { Icon(Icons.AutoMirrored.Filled.WrapText, stringResource(R.string.markdown_wrap_lines), Modifier.size(19.dp)) }
                MessageCopyAction(block.code, compact = true)
            }
            Text(block.code, Modifier.then(if (wrap) Modifier.fillMaxWidth() else Modifier.horizontalScroll(horizontal)).padding(horizontal = 12.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 20.sp), color = MaterialTheme.colorScheme.onSurface)
        }
    }
}

@Composable
private fun MarkdownTableCell(text: String, width: Dp, header: Boolean) {
    val normalized = remember(text) { normalizeHtmlLineBreaks(text) }
    val modifier = Modifier.width(width).padding(horizontal = 12.dp)
    val style = if (header) MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
    else MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = "tnum", color = MaterialTheme.colorScheme.onSurface)
    if (normalized.all { it.isLetterOrDigit() || it.isWhitespace() || it in ".,，。%±:：/()-" } && !normalized.contains("://")) Text(normalized, modifier = modifier, style = style)
    else RichMarkdownRenderer(if (header) "**$normalized**" else normalized, modifier = modifier, textStyle = style)
}

private fun serializeAndroidMarkdownTable(header: List<String>, rows: List<List<String>>): String {
    fun escapeCell(cell: String) = cell.replace("\n", "<br>").replace("|", "\\|").trim()
    val head = "| ${header.joinToString(" | ", transform = ::escapeCell)} |"
    val sep = "| ${header.joinToString(" | ") { "---" }} |"
    val body = rows.map { row -> "| ${header.indices.joinToString(" | ") { escapeCell(row.getOrNull(it).orEmpty()) }} |" }
    return (listOf(head, sep) + body).joinToString("\n")
}

@Composable
fun MarkdownTable(block: MarkdownBlock.Table) {
    val scrollState = rememberScrollState()
    val intrinsic = remember(block) { markdownTableColumnWidthsDp(block.header, block.rows) }
    if (intrinsic.isEmpty()) return
    val markdownSource = remember(block) { serializeAndroidMarkdownTable(block.header, block.rows) }
    var isExpanded by remember(block) { mutableStateOf(false) }
    val density = LocalDensity.current; val shape = RoundedCornerShape(14.dp)
    BoxWithConstraints(Modifier.fillMaxWidth().clip(shape).background(MaterialTheme.colorScheme.surface).border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.14f), shape)) {
        val viewport = if (constraints.hasBoundedWidth) constraints.maxWidth else 0
        val widths = remember(intrinsic, viewport, density) {
            with(density) {
                val pixels = intrinsic.map { it.dp.roundToPx() }
                val extra = (viewport - pixels.sum()).coerceAtLeast(0)
                pixels.mapIndexed { idx, w -> (w + extra / pixels.size + if (idx < extra % pixels.size) 1 else 0).toDp() }
            }
        }
        val tableWidth = widths.fold(0.dp) { acc, w -> acc + w }
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.22f))
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.End,
            ) {
                MessageCopyAction(markdownSource, compact = true)
                IconButton(onClick = { isExpanded = true }, modifier = Modifier.size(48.dp)) {
                    Icon(
                        imageVector = Icons.Filled.OpenInFull,
                        contentDescription = stringResource(R.string.common_expand),
                        modifier = Modifier.size(17.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            androidx.compose.material3.HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
            Column(Modifier.horizontalScroll(scrollState)) {
                Row(Modifier.background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.28f)).padding(vertical = 10.dp)) {
                    widths.forEachIndexed { col, w -> MarkdownTableCell(block.header.getOrNull(col).orEmpty(), w, header = true) }
                }
                androidx.compose.material3.HorizontalDivider(Modifier.width(tableWidth), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.72f))
                block.rows.forEachIndexed { i, row ->
                    Row(Modifier.padding(vertical = 9.dp)) {
                        widths.forEachIndexed { col, w -> MarkdownTableCell(row.getOrNull(col).orEmpty(), w, header = false) }
                    }
                    if (i < block.rows.lastIndex) androidx.compose.material3.HorizontalDivider(Modifier.width(tableWidth), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f))
                }
            }
        }
    }

    if (isExpanded) {
        Dialog(onDismissRequest = { isExpanded = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            val modalHScroll = rememberScrollState()
            val modalVScroll = rememberScrollState()
            val expandedWidths = remember(intrinsic) { intrinsic.map { it.dp } }
            val expandedTableWidth = expandedWidths.fold(0.dp) { acc, w -> acc + w }
            Column(modifier = Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.End,
                ) {
                    MessageCopyAction(markdownSource, compact = true)
                    IconButton(onClick = { isExpanded = false }, modifier = Modifier.size(48.dp)) {
                        Icon(
                            imageVector = Icons.Filled.Close,
                            contentDescription = stringResource(R.string.common_close),
                            modifier = Modifier.size(19.dp),
                            tint = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
                androidx.compose.material3.HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                Column(Modifier.fillMaxSize().verticalScroll(modalVScroll).horizontalScroll(modalHScroll).padding(12.dp)) {
                    Row(Modifier.background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.28f)).padding(vertical = 10.dp)) {
                        expandedWidths.forEachIndexed { col, w -> MarkdownTableCell(block.header.getOrNull(col).orEmpty(), w, header = true) }
                    }
                    androidx.compose.material3.HorizontalDivider(Modifier.width(expandedTableWidth), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.72f))
                    block.rows.forEachIndexed { i, row ->
                        Row(Modifier.padding(vertical = 9.dp)) {
                            expandedWidths.forEachIndexed { col, w -> MarkdownTableCell(row.getOrNull(col).orEmpty(), w, header = false) }
                        }
                        if (i < block.rows.lastIndex) androidx.compose.material3.HorizontalDivider(Modifier.width(expandedTableWidth), thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f))
                    }
                }
            }
        }
    }
}

private fun delimitBareWebURLs(source: String): String {
    if (!source.contains("http://", ignoreCase = true) && !source.contains("https://", ignoreCase = true)) return source
    val len = source.length
    val out = StringBuilder(len + 16)
    fun isAsciiAlnum(ch: Char) = ch.code.let { it in 0x30..0x39 || it in 0x41..0x5A || it in 0x61..0x7A }
    fun isForbiddenPreceding(ch: Char) = isAsciiAlnum(ch) || ch in "=\"'<(_-"
    fun isUrlTerminator(ch: Char): Boolean {
        val code = ch.code
        return code <= 0x20 || code == 0x7F || code == 0xA0 || ch in "<>\"'`" ||
            code in 0x2000..0x206F || code in 0x3000..0x30FF || code in 0x3400..0x4DBF ||
            code in 0x4E00..0x9FFF || code in 0xAC00..0xD7AF || code in 0xF900..0xFAFF ||
            code in 0xFE30..0xFE4F || code in 0xFF00..0xFFEF || ch.isWhitespace()
    }
    fun matchSchemeLength(idx: Int): Int = when {
        source.regionMatches(idx, "https://", 0, 8, ignoreCase = true) -> 8
        source.regionMatches(idx, "http://", 0, 7, ignoreCase = true) -> 7
        else -> 0
    }
    fun findBalancedParenEnd(openParen: Int): Int {
        var depth = 0; var j = openParen
        while (j < len) {
            val ch = source[j]
            if (ch == '\\' && j + 1 < len) { j += 2; continue }
            if (ch == '\n' && j + 1 < len && source[j + 1] == '\n') return -1
            if (ch == '(') depth++ else if (ch == ')' && --depth == 0) return j + 1
            j++
        }
        return -1
    }
    fun findInlineLinkEnd(openBracket: Int): Int {
        var depth = 0; var j = openBracket
        while (j < len) {
            val ch = source[j]
            if (ch == '\\' && j + 1 < len) { j += 2; continue }
            if (ch == '\n' && j + 1 < len && source[j + 1] == '\n') return -1
            if (ch == '`') { j = skipBacktickSpan(source, j); continue }
            if (ch == '[') depth++
            else if (ch == ']' && --depth == 0) return if (j + 1 < len && source[j + 1] == '(') findBalancedParenEnd(j + 1) else -1
            j++
        }
        return -1
    }
    fun trimTrailingPunctuation(start: Int, end: Int): Int {
        var e = end
        while (e > start) {
            val last = source[e - 1]
            when (last) {
                '.', ',', ';', ':', '!', '?' -> e--
                ')', ']', '}' -> {
                    val open = if (last == ')') '(' else if (last == ']') '[' else '{'
                    var opens = 0; var closes = 0
                    for (k in start until e) { if (source[k] == open) opens++ else if (source[k] == last) closes++ }
                    if (closes > opens) e-- else return e
                }
                else -> return e
            }
        }
        return e
    }
    fun hasValidHost(start: Int, end: Int): Boolean {
        var h = start
        while (h < end && source[h] !in "/?#") h++
        return h > start && (start until h).any { isAsciiAlnum(source[it]) }
    }

    var i = 0; var atLineStart = true; var fenceChar = '\u0000'; var fenceLen = 0
    while (i < len) {
        if (atLineStart) {
            val lineEnd = source.indexOf('\n', i).let { if (it == -1) len else it }
            val nextLine = if (lineEnd < len) lineEnd + 1 else lineEnd
            var indentEnd = i
            while (indentEnd < lineEnd && indentEnd - i < 3 && (source[indentEnd] == ' ' || source[indentEnd] == '\t')) indentEnd++
            if (fenceChar != '\u0000') {
                if (indentEnd < lineEnd && source[indentEnd] == fenceChar) {
                    var run = 0; while (indentEnd + run < lineEnd && source[indentEnd + run] == fenceChar) run++
                    if (run >= fenceLen && (indentEnd + run until lineEnd).all { source[it] in " \t\r" }) { fenceChar = '\u0000'; fenceLen = 0 }
                }
                out.append(source, i, nextLine); i = nextLine; continue
            } else if (indentEnd < lineEnd && (source[indentEnd] == '`' || source[indentEnd] == '~')) {
                val marker = source[indentEnd]
                var run = 0; while (indentEnd + run < lineEnd && source[indentEnd + run] == marker) run++
                if (run >= 3 && (marker != '`' || (indentEnd + run until lineEnd).none { source[it] == '`' })) {
                    fenceChar = marker; fenceLen = run; out.append(source, i, nextLine); i = nextLine; continue
                }
            }
        }
        val ch = source[i]
        if (ch == '\n') { out.append(ch); i++; atLineStart = true; continue }
        atLineStart = false
        if (ch == '\\' && i + 1 < len) { out.append(source, i, i + 2); atLineStart = source[i + 1] == '\n'; i += 2; continue }
        if (ch == '`') { val end = skipBacktickSpan(source, i); out.append(source, i, end); atLineStart = source[end - 1] == '\n'; i = end; continue }
        if (ch == '<' && matchSchemeLength(i + 1) > 0) {
            var j = i + 1; while (j < len && source[j] != '>' && source[j] != '<' && !source[j].isWhitespace()) j++
            if (j < len && source[j] == '>') { out.append(source, i, j + 1); i = j + 1; continue }
        }
        if (ch == '[') {
            val linkEnd = findInlineLinkEnd(i)
            if (linkEnd >= 0) { out.append(source, i, linkEnd); atLineStart = source[linkEnd - 1] == '\n'; i = linkEnd; continue }
        }
        if (ch == ']' && i + 1 < len && source[i + 1] == '(') {
            val destEnd = findBalancedParenEnd(i + 1)
            if (destEnd >= 0) { out.append(source, i, destEnd); atLineStart = source[destEnd - 1] == '\n'; i = destEnd; continue }
        }
        val schemeLen = matchSchemeLength(i)
        if (schemeLen > 0) {
            if (i == 0 || !isForbiddenPreceding(source[i - 1])) {
                var urlEnd = i + schemeLen
                while (urlEnd < len && !isUrlTerminator(source[urlEnd])) urlEnd++
                urlEnd = trimTrailingPunctuation(i + schemeLen, urlEnd)
                if (hasValidHost(i + schemeLen, urlEnd)) { out.append('<').append(source, i, urlEnd).append('>'); i = urlEnd; continue }
            }
            out.append(source, i, i + schemeLen); i += schemeLen; continue
        }
        out.append(ch); i++
    }
    return out.toString()
}


