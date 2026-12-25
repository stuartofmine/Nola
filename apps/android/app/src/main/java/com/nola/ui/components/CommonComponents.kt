package com.nola.ui.components

import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.widget.Toast
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.*
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AgentCoreNative
import com.nola.core.AgentPermissionInstruction
import com.nola.core.normalizedPermissionInstruction
import com.nola.ui.screen.chat.MessageCopyAction
import com.nola.util.hostToolContainsSensitiveData
import com.nola.util.httpToolUriOrNull
import com.nola.util.redactHostToolText
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Native hover/long-press help; the caller keeps its labelled SVG content. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NolaIconButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    interactionSource: MutableInteractionSource? = null,
    content: @Composable () -> Unit,
) {
    TooltipBox(
        positionProvider = TooltipDefaults.rememberPlainTooltipPositionProvider(),
        tooltip = { PlainTooltip { Text(label) } },
        state = rememberTooltipState(),
    ) {
        IconButton(onClick, modifier, enabled, interactionSource = interactionSource, content = content)
    }
}

internal fun openableToolUri(raw: String?): String? = httpToolUriOrNull(raw)

private const val HOST_TOOL_SCREENSHOT_MAX_BYTES = 5 * 1024 * 1024
private data class HostToolScreenshotLoad(val loading: Boolean = true, val bitmap: Bitmap? = null)

internal fun hostToolStatusStringRes(status: String, error: Boolean): Int? = when (val n = status.trim().lowercase()) {
    "permission_required", "permissionrequired", "waiting_for_permission" -> R.string.chat_host_tool_status_permission_required
    "running" -> R.string.chat_host_tool_status_running
    "error", "failed" -> R.string.chat_host_tool_status_failed
    "cancelled", "canceled" -> R.string.canonical_cancelled
    "pending" -> R.string.canonical_pending
    "waiting_for_input" -> R.string.canonical_waiting_input
    "sealed" -> R.string.canonical_sealed
    "skipped" -> R.string.scheduled_result_skipped
    "", "unknown" -> if (error) R.string.chat_host_tool_status_failed else R.string.chat_cache_unknown
    "done", "completed", "complete", "finished", "succeeded", "success" ->
        if (error) R.string.chat_host_tool_status_failed else R.string.chat_host_tool_status_succeeded
    else -> if (error) R.string.chat_host_tool_status_failed else null
}

private const val HOST_TOOL_DISPLAY_NAME_NONE = 0
private val hostToolDisplayNameResCache = ConcurrentHashMap<String, Int>()
private val HOST_TOOL_NAME_SEPARATOR_REGEX = Regex("[\\s-]+")
private val HOST_TOOL_FILE_PATH_PATTERNS = listOf(
    Regex("(?im)(?:^|[,{\\s])path\\s*[:=]\\s*[\\\"']?([^,}\\n\\\"']+)"),
    Regex("(?im)\\\"path\\\"\\s*:\\s*\\\"([^\\\"]+)\\\""),
)

internal fun hostToolDisplayNameStringRes(toolName: String): Int? {
    val normalized = toolName.trim().lowercase().replace(HOST_TOOL_NAME_SEPARATOR_REGEX, "_")
    val cached = hostToolDisplayNameResCache.getOrPut(normalized) {
        when {
            normalized.startsWith("chrome_") || normalized.startsWith("browser_") -> R.string.chat_host_tool_name_browser
            normalized.startsWith("computer_") -> R.string.chat_host_tool_name_computer
            normalized.startsWith("skill_") -> R.string.chat_host_tool_name_skill
            normalized.startsWith("mcp_") -> R.string.chat_host_tool_name_mcp
            normalized.startsWith("background_") -> R.string.chat_host_tool_name_background
            else -> when (runCatching {
                AgentCoreNative.nativeToolMetadata(normalized.toByteArray(Charsets.UTF_8))?.toString(Charsets.UTF_8)
                    ?.let { (Json.parseToJsonElement(it) as? JsonObject)?.get("display_category") as? JsonPrimitive }?.content
            }.getOrNull()) {
                "read_output" -> R.string.chat_host_tool_name_read_output
                "search_tools" -> R.string.chat_host_tool_name_search_tools
                "web_search" -> R.string.chat_host_tool_name_web_search
                "web_read" -> R.string.chat_host_tool_name_web_read
                "memory" -> R.string.chat_host_tool_name_memory
                "subtask" -> R.string.chat_host_tool_name_subtask
                else -> HOST_TOOL_DISPLAY_NAME_NONE
            }
        }
    }
    return cached.takeIf { it != HOST_TOOL_DISPLAY_NAME_NONE }
}

@Composable
internal fun hostToolDisplayName(toolName: String, title: String? = null): String {
    BuiltinToolNames.label(toolName, title, LocalConfiguration.current.locales[0])?.let { return it }
    if (!title.isNullOrBlank() && title != toolName) return title
    val normalized = toolName.trim()
    return hostToolDisplayNameStringRes(normalized)?.let { stringResource(it) }
        ?: if (normalized.isBlank()) stringResource(R.string.chat_host_tool_name_generic)
        else stringResource(R.string.chat_host_tool_name_unknown_format, normalized)
}

internal fun hostToolIsBrowserTool(toolName: String): Boolean = toolName.trim().startsWith("chrome_native_")
internal fun hostToolIsComputerTool(toolName: String): Boolean = toolName.trim().startsWith("computer_")
internal fun hostToolShouldShowComputerScreenshotHint(toolName: String, containsSensitiveData: Boolean, screenshotUri: String?): Boolean =
    !containsSensitiveData && screenshotUri != null && hostToolIsComputerTool(toolName)

@Composable
private fun hostToolStatusText(status: String, error: Boolean): String =
    hostToolStatusStringRes(status, error)?.let { stringResource(it) } ?: status.trim()

internal enum class HostToolVisualKind { Running, Completed, Failed, PermissionRequired, Neutral }

internal fun resolveHostToolVisualKind(status: String, error: Boolean): HostToolVisualKind = when (hostToolStatusStringRes(status, error)) {
    R.string.chat_host_tool_status_running -> HostToolVisualKind.Running
    R.string.chat_host_tool_status_permission_required -> HostToolVisualKind.PermissionRequired
    R.string.chat_host_tool_status_failed -> HostToolVisualKind.Failed
    R.string.chat_host_tool_status_succeeded -> HostToolVisualKind.Completed
    else -> HostToolVisualKind.Neutral
}

@Composable
private fun hostToolTint(status: String, error: Boolean): Color = when (resolveHostToolVisualKind(status, error)) {
    HostToolVisualKind.Running -> MaterialTheme.colorScheme.primary
    HostToolVisualKind.PermissionRequired -> NolaColors.warning
    HostToolVisualKind.Failed -> MaterialTheme.colorScheme.error
    HostToolVisualKind.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
    HostToolVisualKind.Completed -> NolaColors.success
}

internal fun thinkingExpandedAfterStatusChange(current: Boolean, finished: Boolean, userChangedExpansion: Boolean): Boolean =
    if (userChangedExpansion) current else !finished

internal val ThinkingBodyVisibleCharactersKey = SemanticsPropertyKey<Int>("ThinkingBodyVisibleCharacters")

@Composable
fun StreamingDotsIndicator(modifier: Modifier = Modifier) {
    val ink = MaterialTheme.colorScheme.onSurfaceVariant
    val phase = if (android.animation.ValueAnimator.areAnimatorsEnabled()) {
        rememberInfiniteTransition(label = "streaming-dots").animateFloat(
            0f, 1f, infiniteRepeatable(tween(1260, easing = LinearEasing)), label = "streaming-dots-wave",
        )
    } else null
    Canvas(modifier.padding(vertical = 6.dp).size(20.dp, 12.dp)) {
        repeat(3) { index ->
            val wave = phase?.let { (0.5 + 0.5 * kotlin.math.cos((it.value - index * 0.16) * 2 * Math.PI)).toFloat() } ?: 0.5f
            drawCircle(
                color = ink.copy(alpha = 0.32f + 0.60f * wave),
                radius = 1.75.dp.toPx(),
                center = Offset((3 + index * 7).dp.toPx(), center.y + (0.5f - wave) * 2.dp.toPx()),
            )
        }
    }
}

@Composable
private fun WaitingForReply(modifier: Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(R.string.chat_thinking), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        StreamingDotsIndicator()
    }
}

@Composable
fun ThinkingBlock(thinking: String, finished: Boolean, modifier: Modifier = Modifier, initiallyExpanded: Boolean = !finished) {
    val haptics = rememberNolaHaptics()
    if (thinking.isBlank()) {
        if (!finished) WaitingForReply(modifier.testTag("assistant.reasoning.block").semantics { this[ThinkingBodyVisibleCharactersKey] = 0 })
        return
    }
    var expanded by remember { mutableStateOf(initiallyExpanded) }
    var userChangedExpansion by remember { mutableStateOf(false) }
    LaunchedEffect(finished) { expanded = thinkingExpandedAfterStatusChange(expanded, finished, userChangedExpansion) }
    val pulseAlpha = if (!finished) {
        rememberInfiniteTransition(label = "assistant-state-pulse")
            .animateFloat(0.12f, 0.28f, infiniteRepeatable(tween(1_450), RepeatMode.Reverse), label = "assistant-state-alpha").value
    } else 0.20f
    val disclosureRotation by animateFloatAsState(if (expanded) 180f else 0f, disclosureTween(true), label = "thinking-disclosure-rotation")
    val cardBackground by animateColorAsState(
        when {
            !finished -> MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
            expanded -> MaterialTheme.colorScheme.surfaceContainerHigh
            else -> MaterialTheme.colorScheme.surfaceContainer
        },
        disclosureTween(true), label = "thinking-card-background",
    )
    val cardBorder by animateColorAsState(
        if (!finished) MaterialTheme.colorScheme.primary.copy(alpha = 0.38f) else NolaColors.hairlineBorder,
        disclosureTween(true), label = "thinking-card-border",
    )
    AnimatedVisibility(
        visible = thinking.isNotEmpty(),
        modifier = modifier.testTag("assistant.reasoning.block").semantics { this[ThinkingBodyVisibleCharactersKey] = if (expanded) thinking.length else 0 },
        enter = nolaDisclosureEnter(true), exit = nolaDisclosureExit(true),
    ) {
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.lg)).background(cardBackground)
                .border(BorderStroke(0.75.dp, cardBorder), RoundedCornerShape(NolaRadius.lg)).padding(horizontal = 10.dp, vertical = 4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable(
                    role = Role.Button,
                    onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand),
                ) { haptics.selection(); userChangedExpansion = true; expanded = !expanded }
                    .heightIn(min = 48.dp).padding(horizontal = 4.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (finished) {
                    Icon(Icons.Filled.AutoAwesome, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.85f))
                } else {
                    CircularProgressIndicator(Modifier.size(15.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.primary,
                        trackColor = MaterialTheme.colorScheme.primary.copy(alpha = pulseAlpha))
                }
                Spacer(Modifier.width(8.dp))
                AnimatedContent(
                    targetState = finished,
                    transitionSpec = { fadeIn(tween(180)) togetherWith fadeOut(tween(150)) },
                    label = "thinking-header-title",
                    modifier = Modifier.weight(1f),
                ) { isDone ->
                    Text(
                        text = stringResource(if (isDone) R.string.thinking_process else R.string.chat_thinking),
                        style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                        color = if (isDone) MaterialTheme.colorScheme.onSurface.copy(alpha = 0.88f) else MaterialTheme.colorScheme.onSurface,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                }
                Icon(Icons.Filled.ExpandMore, null, Modifier.size(18.dp).graphicsLayer { rotationZ = disclosureRotation },
                    tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(true), exit = nolaDisclosureExit(true)) {
                ThinkingBody(thinking, Modifier.padding(start = 24.dp, end = 6.dp, bottom = 8.dp), finished)
            }
        }
    }
}

internal fun formatLiveThinkingPreview(thinking: String, finished: Boolean, maxChars: Int = 2400, maxLines: Int = 18): String {
    val trimmed = thinking.trim()
    if (trimmed.isEmpty() || finished) return trimmed
    val tail = if (trimmed.length > maxChars) trimmed.takeLast(maxChars) else trimmed
    val lines = tail.split('\n')
    return when {
        lines.size > maxLines -> "…\n" + lines.takeLast(maxLines).joinToString("\n")
        trimmed.length > maxChars -> "…$tail"
        else -> tail
    }
}

/** Shared public reasoning body. Bounded height with rolling bottom scroll during live runs. */
@Composable
internal fun ThinkingBody(thinking: String, modifier: Modifier = Modifier, finished: Boolean = true) {
    val scrollState = rememberScrollState()
    val displayText = remember(thinking, finished) { formatLiveThinkingPreview(thinking, finished) }
    var followBottom by remember { mutableStateOf(true) }
    LaunchedEffect(scrollState.isScrollInProgress, scrollState.value, scrollState.maxValue) {
        if (scrollState.isScrollInProgress) followBottom = scrollState.maxValue == 0 || (scrollState.maxValue - scrollState.value) <= 24
        else if (scrollState.maxValue > 0 && (scrollState.maxValue - scrollState.value) <= 24) followBottom = true
    }
    LaunchedEffect(displayText.length, finished) {
        if (!finished && followBottom && !scrollState.isScrollInProgress && scrollState.maxValue > 0) scrollState.scrollTo(scrollState.maxValue)
    }
    Box(modifier.fillMaxWidth().heightIn(max = if (finished) 240.dp else 180.dp).verticalScroll(scrollState)) {
        Text(displayText, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.88f))
    }
}

@Composable
fun HostToolCard(
    toolName: String,
    status: String,
    modifier: Modifier = Modifier,
    argsPreview: String = "",
    resultSummary: String? = null,
    detailPreview: String? = null,
    fullOutputRef: String? = null,
    recovery: String? = null,
    nextAction: String? = null,
    screenshotUrl: String? = null,
    finalUrl: String? = null,
    pageTitle: String? = null,
    downloadUrl: String? = null,
    downloadFilename: String? = null,
    screenshotWarning: String? = null,
    sensitive: Boolean = false,
    error: Boolean = false,
) {
    var expanded by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    fun openUriOrToast(uri: String) {
        runCatching { uriHandler.openUri(uri) }.onFailure {
            Toast.makeText(context, context.getString(R.string.common_open_link_failed), Toast.LENGTH_SHORT).show()
        }
    }
    val screenshotUri = openableToolUri(screenshotUrl)
    val finalUri = openableToolUri(finalUrl)
    val downloadUri = openableToolUri(downloadUrl)
    val containsSensitiveData = sensitive || hostToolContainsSensitiveData(
        argsPreview, resultSummary, detailPreview, fullOutputRef, nextAction,
        screenshotUrl, finalUrl, pageTitle, downloadUrl, downloadFilename, screenshotWarning,
    )
    val redactedSummary = redactHostToolText(resultSummary)
    val redactedDetail = redactHostToolText(detailPreview).trim().take(8_000)
    val visibleFullOutputRef = redactHostToolText(fullOutputRef).trim()
    val recoveryGuidance = when (recovery) {
        "retry_idempotent" -> stringResource(R.string.chat_host_tool_recovery_retry)
        "inspect_then_retry" -> stringResource(R.string.chat_host_tool_recovery_inspect)
        "recovery_decision_required" -> stringResource(R.string.chat_host_tool_recovery_review)
        "correct_or_alternate" -> stringResource(R.string.chat_host_tool_recovery_correct)
        else -> redactHostToolText(nextAction).trim()
    }
    val redactedArgs = redactHostToolText(argsPreview).trim()
    val fileSummary = hostToolFileSummary(redactedArgs)
    val isFilePayloadTool = hostToolCarriesFilePayload(toolName, redactedArgs)
    val visibleSummary = if (isFilePayloadTool) fileSummary else redactedSummary.take(1200)
    val visibleArgs = if (isFilePayloadTool) "" else redactedArgs.take(1200)
    val redactedScreenshotWarning = redactHostToolText(screenshotWarning).takeIf { it.isNotBlank() }
    val visualKind = resolveHostToolVisualKind(status, error)
    val tint = hostToolTint(status, error)
    val icon = when (visualKind) {
        HostToolVisualKind.Failed -> Icons.Filled.Error
        HostToolVisualKind.PermissionRequired -> Icons.Filled.Warning
        HostToolVisualKind.Completed -> Icons.Filled.CheckCircle
        HostToolVisualKind.Neutral, HostToolVisualKind.Running -> hostToolIcon(toolName)
    }
    val iconGap = 8.dp
    Column(modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth().clickable(role = Role.Button) { expanded = !expanded }.heightIn(min = 48.dp).padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            HostToolStatusGlyph(icon, tint, running = visualKind == HostToolVisualKind.Running)
            Spacer(Modifier.width(iconGap))
            Column(Modifier.weight(1f)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(hostToolDisplayName(toolName), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Text(hostToolStatusText(status, error), style = MaterialTheme.typography.labelSmall, color = tint, fontWeight = FontWeight.Medium)
                }
                if (!containsSensitiveData && visibleSummary.isNotBlank()) {
                    Spacer(Modifier.height(4.dp))
                    Text(
                        visibleSummary, style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis,
                        color = if (visualKind == HostToolVisualKind.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.88f),
                    )
                }
            }
            NolaDisclosureChevron(expanded, Modifier.size(18.dp), stringResource(if (expanded) R.string.common_collapse else R.string.common_expand), reasoning = true)
        }
        AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(true), exit = nolaDisclosureExit(true)) {
            Column(Modifier.padding(start = hostToolGlyphSize + iconGap)) {
                if (!containsSensitiveData) {
                    ToolPayloadPanel(redactedDetail.ifBlank { visibleSummary }, visibleArgs, visualKind == HostToolVisualKind.Failed)
                    if (fileSummary.isNotBlank() && (fileSummary != visibleSummary || redactedDetail.isNotBlank())) {
                        HostToolDetailBlock(stringResource(R.string.chat_host_tool_files), fileSummary)
                    }
                    if (visibleFullOutputRef.isNotBlank()) HostToolDetailBlock(stringResource(R.string.chat_host_tool_full_output), visibleFullOutputRef)
                    if (recoveryGuidance.isNotBlank()) HostToolDetailBlock(stringResource(R.string.chat_host_tool_recovery_title), recoveryGuidance)
                }
                if (redactedScreenshotWarning != null) {
                    Spacer(Modifier.height(4.dp))
                    Text(stringResource(R.string.chat_host_tool_screenshot_warning, redactedScreenshotWarning), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.tertiary)
                }
                if (containsSensitiveData) {
                    Spacer(Modifier.height(6.dp))
                    Text(stringResource(R.string.chat_host_tool_sensitive_result_hidden), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.tertiary)
                }
                if (hostToolShouldShowComputerScreenshotHint(toolName, containsSensitiveData, screenshotUri)) {
                    Spacer(Modifier.height(6.dp))
                    Text(stringResource(R.string.chat_host_tool_computer_screenshot_hint), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (!containsSensitiveData && screenshotUri != null) {
                    Spacer(Modifier.height(8.dp))
                    HostToolScreenshotPreview(screenshotUri, onOpen = { openUriOrToast(screenshotUri) })
                }
                val actionLinks = if (containsSensitiveData) emptyList() else listOfNotNull(
                    screenshotUri?.let { it to stringResource(R.string.chat_host_tool_open_screenshot) },
                    finalUri?.let { it to (pageTitle?.takeIf { t -> t.isNotBlank() } ?: stringResource(R.string.chat_host_tool_open_url)) },
                    downloadUri?.let { it to (downloadFilename?.takeIf { f -> f.isNotBlank() } ?: stringResource(R.string.chat_host_tool_open_download)) },
                )
                if (actionLinks.isNotEmpty()) {
                    Spacer(Modifier.height(6.dp))
                    @OptIn(ExperimentalLayoutApi::class)
                    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        actionLinks.forEach { (uri, label) ->
                            TextButton(onClick = { openUriOrToast(uri) }) { Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ToolPayloadPanel(output: String, input: String, failed: Boolean, onRead: ((Boolean, String, String) -> Unit)? = null) {
    if (output.isBlank() && input.isBlank()) return
    var inputSelected by remember { mutableStateOf(false) }
    val showInput = output.isBlank() || (inputSelected && input.isNotBlank())
    val content = if (showInput) input else output
    val labels = listOf(stringResource(R.string.chat_host_tool_result), stringResource(R.string.chat_host_tool_parameters))
    val ink = MaterialTheme.colorScheme.onSurface
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(ink.copy(alpha = 0.045f)).padding(horizontal = 12.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                labels.forEachIndexed { index, label ->
                    val isInput = index == 1
                    if ((if (isInput) input else output).isBlank()) return@forEachIndexed
                    val active = isInput == showInput
                    val toggle = if (input.isBlank() || output.isBlank()) Modifier else Modifier.selectable(active, role = Role.Tab) { inputSelected = isInput }
                    Box(toggle.heightIn(min = 48.dp).drawBehind { if (active) drawRect(ink, Offset(0f, size.height - 2.dp.toPx())) }, contentAlignment = Alignment.Center) {
                        Text(label, style = MaterialTheme.typography.labelMedium, color = if (active) ink else MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
            if (content.isNotBlank()) {
                MessageCopyAction(content, compact = true)
            }
            if (onRead != null && content.length > 2000) {
                IconButton(
                    onClick = { onRead(showInput, labels[if (showInput) 1 else 0], content) },
                    modifier = Modifier.size(48.dp),
                ) {
                    Icon(
                        Icons.Filled.OpenInFull,
                        contentDescription = stringResource(R.string.canonical_reader_open),
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        HorizontalDivider(color = ink.copy(alpha = 0.10f))
        key(showInput) {
            SelectionContainer {
                Text(
                    if (onRead != null && content.length > 2000) content.take(2000) + "…" else content,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 180.dp).verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
                    style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace,
                    color = if (failed && !showInput) MaterialTheme.colorScheme.error else ink,
                )
            }
        }
    }
}

internal fun hostToolIcon(toolName: String): ImageVector {
    val n = toolName.trim().lowercase().replace(HOST_TOOL_NAME_SEPARATOR_REGEX, "_")
    return when {
        n == "pty_screenshot" -> Icons.Filled.PhotoCamera
        n.startsWith("pty_") -> Icons.Filled.Terminal
        hostToolIsBrowserTool(toolName) || n.contains("search") || n.contains("web") -> Icons.Filled.Public
        n.contains("file") || n.contains("read") || n.contains("write") -> Icons.Filled.Description
        else -> Icons.Filled.Computer
    }
}

private val hostToolGlyphSize = 28.dp

@Composable
private fun HostToolStatusGlyph(icon: ImageVector, tint: Color, running: Boolean) {
    val pulse = if (running) {
        rememberInfiniteTransition(label = "tool-status")
            .animateFloat(0.88f, 1.12f, infiniteRepeatable(tween(1_300), RepeatMode.Reverse), label = "tool-status-pulse").value
    } else 1f
    Box(Modifier.size(hostToolGlyphSize), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(26.dp).graphicsLayer {
                scaleX = pulse; scaleY = pulse; alpha = if (running) 0.15f else 0.12f
            }.clip(CircleShape).background(tint),
        )
        if (running) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = tint, trackColor = tint.copy(alpha = 0.24f))
        else Icon(icon, null, Modifier.size(16.dp), tint = tint)
    }
}

@Composable
private fun HostToolDetailBlock(title: String, text: String) {
    Column(
        Modifier.fillMaxWidth().padding(top = 8.dp).clip(RoundedCornerShape(NolaRadius.sm))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f)).padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        Text(title, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(text, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

private fun hostToolFileSummary(argsPreview: String): String =
    if (argsPreview.isBlank()) ""
    else HOST_TOOL_FILE_PATH_PATTERNS.flatMap { r -> r.findAll(argsPreview).map { it.groupValues[1].trim() }.toList() }
        .filter(String::isNotBlank).distinct().take(8).joinToString("\n")

private val FILE_PAYLOAD_TOOL_TOKENS = listOf(
    "read_file", "write_file", "edit_file", "apply_patch", "create_file", "delete_file",
    "move_file", "copy_file", "notebook", "document", "spreadsheet", "presentation",
)

private fun hostToolCarriesFilePayload(toolName: String, argsPreview: String): Boolean =
    hostToolFileSummary(argsPreview).isNotBlank() || FILE_PAYLOAD_TOOL_TOKENS.any(toolName.lowercase().replace('-', '_')::contains)

@Composable
private fun HostToolScreenshotPreview(screenshotUri: String, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val cachedBitmap = remember(screenshotUri) { NolaBitmapLruCache.get("screenshot|$screenshotUri") }
    var load by remember(screenshotUri) {
        mutableStateOf(if (cachedBitmap != null) HostToolScreenshotLoad(false, cachedBitmap) else HostToolScreenshotLoad())
    }
    LaunchedEffect(screenshotUri) {
        if (load.bitmap != null) return@LaunchedEffect
        load = HostToolScreenshotLoad()
        load = HostToolScreenshotLoad(false, loadHostToolScreenshot(screenshotUri))
    }
    Box(
        modifier.fillMaxWidth().heightIn(min = 48.dp, max = 220.dp).clip(RoundedCornerShape(NolaRadius.md))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f)).clickable(role = Role.Button, onClick = onOpen),
        contentAlignment = Alignment.Center,
    ) {
        when {
            load.bitmap != null -> Image(load.bitmap!!.asImageBitmap(), stringResource(R.string.chat_host_tool_open_screenshot),
                Modifier.fillMaxWidth().heightIn(max = 220.dp), contentScale = ContentScale.Fit)
            load.loading -> Row(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                Text(stringResource(R.string.chat_host_tool_loading_screenshot), style = MaterialTheme.typography.labelSmall)
            }
            else -> Text(stringResource(R.string.chat_host_tool_open_screenshot), Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
        }
    }
}

private suspend fun loadHostToolScreenshot(uri: String): Bitmap? = withContext(Dispatchers.IO) {
    val cacheKey = "screenshot|$uri"
    NolaBitmapLruCache.get(cacheKey)?.let { return@withContext it }
    runCatching {
        val conn = (URL(uri).openConnection() as? HttpURLConnection) ?: return@runCatching null
        conn.connectTimeout = 5_000; conn.readTimeout = 10_000; conn.instanceFollowRedirects = false
        try {
            if (conn.responseCode !in 200..299) return@runCatching null
            val contentType = conn.contentType?.lowercase().orEmpty()
            if (contentType.isNotBlank() && !contentType.startsWith("image/")) return@runCatching null
            val out = ByteArrayOutputStream()
            conn.inputStream.use { input ->
                val buf = ByteArray(8 * 1024); var total = 0
                while (true) {
                    val read = input.read(buf); if (read < 0) break
                    total += read; if (total > HOST_TOOL_SCREENSHOT_MAX_BYTES) return@runCatching null
                    out.write(buf, 0, read)
                }
            }
            BitmapFactory.decodeByteArray(out.toByteArray(), 0, out.size())?.also { NolaBitmapLruCache.put(cacheKey, it) }
        } finally { conn.disconnect() }
    }.getOrNull()
}

@Composable
fun PermissionDialog(
    toolName: String,
    message: String,
    executionLocation: String,
    dataBoundary: String,
    validity: String,
    allowLabel: String,
    conversationAllowLabel: String? = null,
    onAllowConversation: (() -> Unit)? = null,
    alwaysAllowLabel: String? = null,
    onAllowAlways: (() -> Unit)? = null,
    onAllow: () -> Unit,
    onDeny: () -> Unit,
    onProvideInstruction: ((String) -> Unit)? = null,
    permissionIdentity: String = toolName,
    permissionInstructions: List<AgentPermissionInstruction> = emptyList(),
    taskAttribution: String? = null,
    pendingCount: Int = 1,
    modifier: Modifier = Modifier,
    allowEnabled: Boolean = true,
    reason: String? = null,
    commandPreview: String? = null,
    targetPreview: String? = null,
    riskLevel: String? = null,
) {
    var instruction by remember(permissionIdentity) { mutableStateOf("") }
    var editingInstruction by remember(permissionIdentity) { mutableStateOf(false) }
    var showingDetails by remember(permissionIdentity) { mutableStateOf(false) }
    val validInstruction = runCatching { normalizedPermissionInstruction(permissionIdentity, permissionInstructions, instruction) }.isSuccess
    val historyFull = permissionInstructions.size >= 16 || permissionInstructions.sumOf {
        it.permissionRequestId.toByteArray(Charsets.UTF_8).size.toLong() + it.instruction.toByteArray(Charsets.UTF_8).size
    } + permissionIdentity.toByteArray(Charsets.UTF_8).size >= 16384
    val haptics = rememberNolaHaptics()
    val context = LocalContext.current
    val displayName = hostToolDisplayName(toolName)
    val rawReasonText = reason?.trim().orEmpty()
    val localizedReason = when {
        rawReasonText.isNotEmpty() -> AndroidPermissionReasonLocalizer.localize(rawReasonText, fallbackTool = displayName)
        AndroidPermissionReasonLocalizer.match(message, fallbackTool = displayName) != null ->
            AndroidPermissionReasonLocalizer.localize(message, fallbackTool = displayName)
        else -> ""
    }
    val previewText = targetPreview?.takeIf { it.isNotBlank() } ?: commandPreview?.trim()?.takeIf { it.isNotEmpty() }
        ?: message.trim().takeIf { it.isNotEmpty() && it != rawReasonText && it != localizedReason }
    val detailsBody = listOfNotNull(
        localizedReason.takeIf { it.isNotBlank() }, previewText, commandPreview?.trim()?.takeIf { it.isNotEmpty() },
        message.trim().takeIf { it.isNotBlank() && it != rawReasonText && it != previewText && it != localizedReason },
    ).distinct().joinToString("\n\n")
    if (showingDetails) {
        NolaAlertDialog(
            onDismissRequest = { showingDetails = false },
            title = { Text(stringResource(R.string.permission_required_title, displayName)) },
            text = {
                Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
                    SelectionContainer { Text(detailsBody.ifBlank { message }) }
                    Spacer(Modifier.height(12.dp))
                    if (!taskAttribution.isNullOrBlank()) PermissionDetailRow(stringResource(R.string.chat_task_agent), taskAttribution)
                    PermissionDetailRow(stringResource(R.string.permission_detail_location), executionLocation)
                    PermissionDetailRow(stringResource(R.string.permission_detail_data), dataBoundary)
                    PermissionDetailRow(stringResource(R.string.permission_detail_validity), validity)
                }
            },
            confirmButton = { TextButton(onClick = { showingDetails = false }) { Text(stringResource(R.string.common_close)) } },
        )
    }
    val isHighRisk = when (riskLevel?.trim()?.lowercase()) {
        "high" -> true
        "normal" -> false
        else -> AndroidPermissionReasonLocalizer.isHighRisk(toolName, message, rawReasonText)
    }
    val accentColor = if (isHighRisk) MaterialTheme.colorScheme.error else NolaColors.warning
    Card(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        border = BorderStroke(1.dp, accentColor.copy(alpha = 0.32f)),
        shape = RoundedCornerShape(NolaRadius.card),
    ) {
        Column(Modifier.padding(14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Surface(shape = RoundedCornerShape(8.dp), color = accentColor.copy(alpha = 0.12f), modifier = Modifier.size(28.dp)) {
                    Box(contentAlignment = Alignment.Center) { Icon(Icons.Filled.Warning, null, Modifier.size(16.dp), tint = accentColor) }
                }
                Text(stringResource(R.string.permission_required_title, displayName), style = MaterialTheme.typography.titleSmall,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (isHighRisk) {
                    Surface(shape = RoundedCornerShape(999.dp), color = MaterialTheme.colorScheme.error.copy(alpha = 0.14f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f))) {
                        Text(stringResource(R.string.permission_high_risk_badge), style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp))
                    }
                }
                if (pendingCount > 1) {
                    Surface(shape = RoundedCornerShape(6.dp), color = MaterialTheme.colorScheme.surfaceVariant) {
                        Text(stringResource(R.string.permission_queue_pending, pendingCount), style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp))
                    }
                }
            }
            if (!taskAttribution.isNullOrBlank()) {
                Spacer(Modifier.height(4.dp))
                Text(stringResource(R.string.permission_from_subagent, taskAttribution), style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (localizedReason.isNotBlank()) {
                Spacer(Modifier.height(8.dp))
                Text(localizedReason, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface)
            }
            if (!previewText.isNullOrBlank()) {
                Spacer(Modifier.height(8.dp))
                Surface(
                    shape = RoundedCornerShape(10.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.16f)), modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.Top) {
                        Box(Modifier.weight(1f).heightIn(max = 132.dp).verticalScroll(rememberScrollState()).padding(vertical = 2.dp)) {
                            SelectionContainer {
                                Text(previewText, style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurface)
                            }
                        }
                        MessageCopyAction(previewText, compact = true)
                    }
                }
            }
            Spacer(Modifier.height(6.dp))
            Text("${stringResource(R.string.permission_detail_location)}: $executionLocation", style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            @OptIn(ExperimentalLayoutApi::class)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                TextButton(onClick = { showingDetails = true }, modifier = Modifier.testTag("permission.details.$permissionIdentity")) {
                    Text(stringResource(R.string.canonical_details))
                }
                if (onProvideInstruction != null) {
                    TextButton(onClick = { editingInstruction = !editingInstruction }, enabled = !historyFull) { Text(stringResource(R.string.permission_add_instruction)) }
                }
            }
            if (!allowEnabled) Text(stringResource(R.string.permission_review_unavailable), style = MaterialTheme.typography.bodySmall)
            if (onProvideInstruction != null) {
                if (historyFull) Text(stringResource(R.string.permission_instruction_history_full))
                if (editingInstruction) {
                    OutlinedTextField(
                        value = instruction, onValueChange = { instruction = it },
                        label = { Text(stringResource(R.string.permission_instruction_label)) },
                        supportingText = { Text(stringResource(if (historyFull) R.string.permission_instruction_history_full else R.string.permission_instruction_limit)) },
                        isError = instruction.trim().toByteArray(Charsets.UTF_8).size > 4096, modifier = Modifier.fillMaxWidth(), maxLines = 6,
                    )
                    TextButton(onClick = { onProvideInstruction(instruction.trim()) }, enabled = validInstruction) {
                        Text(stringResource(R.string.permission_send_instruction))
                    }
                }
            }
            Spacer(Modifier.height(10.dp))
            val config = LocalConfiguration.current
            val stackPrimaryButtons = config.screenWidthDp < 500 || config.fontScale > 1.2f
            val hasConversationAllow = conversationAllowLabel != null && onAllowConversation != null
            val hasAlwaysAllow = alwaysAllowLabel != null && onAllowAlways != null
            val useAlwaysAllow = hasAlwaysAllow && (!hasConversationAllow || alwaysAllowLabel != stringResource(R.string.permission_allow_always))
            val unifiedAllowLabel = if (useAlwaysAllow) alwaysAllowLabel else if (hasConversationAllow) conversationAllowLabel else null
            val onUnifiedAllow = if (useAlwaysAllow) onAllowAlways else if (hasConversationAllow) onAllowConversation else null
            val unifiedAllowTag = if (useAlwaysAllow) "permission.allow-always.$permissionIdentity" else "permission.allow-conversation.$permissionIdentity"
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                PermissionTactileButton(
                    label = allowLabel, enabled = allowEnabled, shape = NolaDialogTokens.buttonShape,
                    colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(allowEnabled), minHeight = 44.dp,
                    modifier = Modifier.fillMaxWidth().testTag("permission.allow-once.$permissionIdentity"),
                    onClick = { haptics.primaryAction(); onAllow() },
                )
                val renderSecondary: @Composable (Modifier) -> Unit = { btnMod ->
                    if (unifiedAllowLabel != null && onUnifiedAllow != null) {
                        PermissionTactileButton(
                            label = unifiedAllowLabel, enabled = allowEnabled, shape = NolaDialogTokens.optionShape,
                            colors = nolaOptionButtonColors(), border = nolaOptionButtonBorder(), minHeight = 42.dp,
                            modifier = btnMod.testTag(unifiedAllowTag), onClick = { haptics.success(); onUnifiedAllow() },
                        )
                    }
                    PermissionTactileButton(
                        label = stringResource(R.string.common_deny), enabled = true, shape = NolaDialogTokens.optionShape,
                        colors = nolaDestructiveButtonColors(), border = nolaDestructiveButtonBorder(), minHeight = 42.dp,
                        modifier = btnMod, onClick = { haptics.warning(); onDeny() },
                    )
                }
                if (unifiedAllowLabel != null && onUnifiedAllow != null && !stackPrimaryButtons) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) { renderSecondary(Modifier.weight(1f)) }
                } else {
                    renderSecondary(Modifier.fillMaxWidth())
                }
            }
        }
    }
}

@Composable
private fun PermissionTactileButton(
    label: String,
    enabled: Boolean,
    shape: Shape,
    colors: ButtonColors,
    border: BorderStroke?,
    minHeight: Dp,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val interaction = remember { MutableInteractionSource() }
    Button(
        onClick = onClick, enabled = enabled, interactionSource = interaction, shape = shape,
        colors = colors, border = border, elevation = nolaFlatButtonElevation(),
        modifier = modifier.nolaTactilePress(interaction, NolaMotion.tactileRowScale).heightIn(min = minHeight),
    ) { Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
fun NolaSwitch(checked: Boolean, onCheckedChange: ((Boolean) -> Unit)?, modifier: Modifier = Modifier, enabled: Boolean = true) {
    val haptics = rememberNolaHaptics()
    val isDark = NolaColors.isDark
    Switch(
        checked = checked,
        onCheckedChange = onCheckedChange?.let { cb -> { next -> haptics.selection(); cb(next) } },
        modifier = modifier, enabled = enabled,
        colors = SwitchDefaults.colors(
            checkedThumbColor = if (isDark) Color(0xFF0A2E1A) else Color.White,
            checkedTrackColor = NolaColors.success,
            checkedBorderColor = Color.Transparent,
            uncheckedThumbColor = if (isDark) Color(0xFFD4D4DC) else Color.White,
            uncheckedTrackColor = if (isDark) Color(0xFF2E2E35) else Color(0xFFE4E4E9),
            uncheckedBorderColor = if (isDark) Color(0xFF484852) else Color(0xFFC4C4CC),
        ),
    )
}

@Composable
private fun NolaBarContainer(
    expanded: Boolean,
    enabled: Boolean,
    role: Role,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier = modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(10.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, role = role, onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand), onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        content()
        NolaDisclosureChevron(expanded = expanded)
    }
}

@Composable
fun NolaDisclosureBar(
    title: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    subtitle: String? = null,
) {
    val haptics = rememberNolaHaptics()
    NolaBarContainer(expanded, enabled, Role.Button, { haptics.selection(); onToggle() }, modifier) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!subtitle.isNullOrBlank()) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
fun NolaDropdownBar(
    value: String,
    expanded: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    label: String? = null,
    enabled: Boolean = true,
) {
    NolaBarContainer(expanded, enabled, Role.DropdownList, onClick, modifier) {
        if (!label.isNullOrBlank()) {
            Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text(
            value, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
            color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun PermissionDetailRow(label: String, value: String) {
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NolaModalBottomSheet(
    onDismissRequest: () -> Unit,
    modifier: Modifier = Modifier,
    sheetState: SheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    content: @Composable ColumnScope.() -> Unit,
) {
    ModalBottomSheet(
        modifier = modifier.dismissImeOnBlankTap(), onDismissRequest = onDismissRequest,
        containerColor = NolaDialogTokens.containerColor, tonalElevation = 0.dp,
        shape = NolaDialogTokens.sheetShape, contentWindowInsets = { WindowInsets(0) },
        sheetState = sheetState, content = content,
    )
}

@Composable
fun NolaActionButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    destructive: Boolean = false,
    content: @Composable RowScope.() -> Unit,
) {
    Button(
        onClick = onClick, enabled = enabled, shape = NolaDialogTokens.buttonShape,
        colors = if (destructive) nolaDestructiveButtonColors() else nolaPrimaryButtonColors(),
        border = if (destructive) nolaDestructiveButtonBorder() else nolaPrimaryButtonBorder(enabled),
        elevation = nolaFlatButtonElevation(), modifier = modifier, content = content,
    )
}

@Composable
internal fun NolaConfirmDialog(
    title: String,
    message: String,
    confirmLabel: String,
    dismissLabel: String = stringResource(R.string.common_cancel),
    destructive: Boolean = true,
    enabled: Boolean = true,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    NolaAlertDialog(
        onDismissRequest = { if (enabled) onDismiss() },
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = {
            NolaActionButton(onClick = onConfirm, enabled = enabled, destructive = destructive, modifier = Modifier.heightIn(min = 44.dp)) {
                Text(confirmLabel)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss, enabled = enabled) { Text(dismissLabel) } },
    )
}

@Composable
fun NolaChoiceFilterChip(
    selected: Boolean,
    onClick: () -> Unit,
    label: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    leadingIcon: (@Composable () -> Unit)? = null,
) {
    FilterChip(
        selected = selected, onClick = onClick, enabled = enabled, shape = CircleShape,
        colors = nolaChoiceChipColors(), border = nolaChoiceChipBorder(enabled, selected),
        leadingIcon = leadingIcon, label = label, modifier = modifier,
    )
}
