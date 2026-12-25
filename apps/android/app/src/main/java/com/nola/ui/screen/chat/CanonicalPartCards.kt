package com.nola.ui.screen.chat

import android.content.*
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.*
import android.provider.MediaStore
import android.util.Base64
import android.widget.Toast
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.*
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.*
import androidx.core.content.FileProvider
import com.nola.R
import com.nola.core.NolaJson
import com.nola.domain.model.AnswerSource
import com.nola.domain.projection.*
import com.nola.ui.components.*
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.io.*
import java.text.DateFormat
import java.util.*

private val prettyToolJson = NolaJson.Pretty
private val PNG_MAGIC = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
private val PDF_MAGIC = "%PDF-".encodeToByteArray()
private val IMAGE_FILENAME_SANITIZE_REGEX = Regex("[^A-Za-z0-9._-]")
private val THINKING_HEADING_REGEX = Regex("(?m)^\\s*#{1,6}\\s+")
private val THINKING_BOLD_REGEX = Regex("\\*\\*(.+?)\\*\\*")
private val THINKING_INLINE_CODE_REGEX = Regex("`([^`]+)`")
private val THINKING_MULTI_NEWLINE_REGEX = Regex("\\n{3,}")
private val IMAGE_EXTENSIONS = listOf(".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".heic", ".heif")
private val TEXT_EXTENSIONS = listOf(
    ".txt", ".md", ".markdown", ".json", ".yaml", ".yml", ".toml", ".xml", ".csv", ".log",
    ".rs", ".kt", ".kts", ".java", ".swift", ".ts", ".tsx", ".js", ".jsx", ".py", ".sh", ".sql", ".html", ".css",
)

/** Production cards read typed canonical facts directly, for both live and restored messages. */
@Composable
internal fun CanonicalActivityCards(
    parts: List<ConversationProjectionV1.Part>,
    isLive: Boolean,
    choices: CanonicalActivityDisclosureChoices,
    onChoicesChanged: (CanonicalActivityDisclosureChoices) -> Unit,
    onReadText: (CanonicalPartTextSnapshot) -> Unit,
    thinkingEnabled: Boolean = true,
    hasStreamingText: Boolean = false,
) {
    require(parts.all {
        it is ConversationProjectionV1.Part.Reasoning ||
            it is ConversationProjectionV1.Part.Tool ||
            it is ConversationProjectionV1.Part.Compaction
    })
    val placeholderId = visibleReasoningPlaceholderId(parts, isLive)
    val visible = parts.filter {
        it !is ConversationProjectionV1.Part.Reasoning ||
            (thinkingEnabled && (!it.summary.isNullOrBlank() || it.partId == placeholderId))
    }
    if (visible.isEmpty()) return
    val expanded = choices.expandedFor(parts) ?: false
    val singleReasoning = visible.singleOrNull() as? ConversationProjectionV1.Part.Reasoning
    val hasReasoning = visible.any { it is ConversationProjectionV1.Part.Reasoning }
    val heading = when {
        isLive -> R.string.chat_processing
        singleReasoning != null -> when {
            reasoningIsFinished(singleReasoning.state, isLive) -> R.string.thinking_process
            singleReasoning.summary.isNullOrBlank() -> R.string.chat_processing
            else -> R.string.chat_thinking
        }
        hasReasoning -> R.string.thinking_process
        else -> R.string.chat_execution_process
    }
    val steps = visible.filter { it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction }
    val singleTool = steps.singleOrNull() as? ConversationProjectionV1.Part.Tool
    val completedStageCounts = summarizeCompletedStageCounts(visible)
    val reasoningOnly = visible.all { it is ConversationProjectionV1.Part.Reasoning }
    val latestLiveThinkingSummary = remember(visible, isLive, hasStreamingText) {
        if (!isLive || hasStreamingText) null
        else visible.asReversed().filterIsInstance<ConversationProjectionV1.Part.Reasoning>().firstOrNull { !it.summary.isNullOrBlank() }?.summary?.trim()
    }
    val hasActiveTool = visible.any { it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES }
    val activeThinkingSummary = if (hasActiveTool) null else latestLiveThinkingSummary
    val isActivelyThinking = activeThinkingSummary != null
    var thinkingStartMs by remember { mutableStateOf<Long?>(null) }
    var thinkingElapsedSec by remember { mutableStateOf<Int?>(null) }
    var prevHasStartedText by remember(parts.firstOrNull()?.partId) { mutableStateOf(hasStreamingText) }
    LaunchedEffect(hasStreamingText) {
        if (hasStreamingText && !prevHasStartedText && expanded) {
            onChoicesChanged(choices.expanded(parts, false))
        }
        prevHasStartedText = hasStreamingText
    }
    LaunchedEffect(isActivelyThinking) {
        if (isActivelyThinking) {
            val start = thinkingStartMs ?: System.currentTimeMillis().also { thinkingStartMs = it }
            while (true) { thinkingElapsedSec = ((System.currentTimeMillis() - start) / 1000L).toInt().coerceAtLeast(0); delay(1000L) }
        } else thinkingStartMs?.let { thinkingElapsedSec = ((System.currentTimeMillis() - it + 500L) / 1000L).toInt().coerceAtLeast(1); thinkingStartMs = null }
    }
    val activeThinkingHeading = remember(activeThinkingSummary) { extractActiveThinkingHeading(activeThinkingSummary) }
    val collapsedStageLabel = when {
        isActivelyThinking -> stringResource(R.string.chat_thinking)
        reasoningOnly -> thinkingElapsedSec?.takeIf { it >= 1 }?.let { stringResource(R.string.chat_thought_for_seconds, it) }
            ?: stringResource(if (isLive && !hasStreamingText) R.string.chat_thinking else R.string.thinking_process)
        isLive -> {
            val activeTool = visible.lastOrNull { it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES } as? ConversationProjectionV1.Part.Tool
            val activeToolIntent = activeTool?.let { t ->
                ((t.input as? JsonObject)?.get("description") as? JsonPrimitive)?.content?.trim()?.takeIf { it.isNotEmpty() }
                    ?: t.title.trim().takeIf { it.isNotEmpty() && !it.equals(t.capabilityId, ignoreCase = true) }
            }
            activeToolIntent ?: stringResource(if (!hasStreamingText && completedStageCounts.isNotEmpty() && activeTool == null) R.string.chat_thinking
                else resolveLiveExecutionNarrativeResId(visible, isLive, hasStreamingText))
        }
        singleTool != null -> hostToolDisplayName(singleTool.capabilityId)
        completedStageCounts.isNotEmpty() -> buildList { for ((s, c) in completedStageCounts) add(stringResource(s.doneSummaryResId(), c)) }.joinToString(" · ")
        else -> stringResource(heading)
    }
    val liveThinkingSuffix = remember(isActivelyThinking, thinkingElapsedSec, activeThinkingHeading) {
        if (!isActivelyThinking) null
        else buildList {
            thinkingElapsedSec?.takeIf { it >= 1 }?.let { add("${it}s") }
            activeThinkingHeading?.takeIf { it.isNotBlank() }?.let { add(it) }
        }.takeIf { it.isNotEmpty() }?.joinToString(" · ")
    }
    val stageGroups = remember(visible) { groupActivityPartsByStage(visible) }
    val cardShape = RoundedCornerShape(12.dp)
    val surfaceBg by androidx.compose.animation.animateColorAsState(
        targetValue = when {
            reasoningOnly && !expanded -> Color.Transparent
            expanded -> MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.88f)
            else -> MaterialTheme.colorScheme.surfaceContainer.copy(alpha = 0.72f)
        },
        animationSpec = com.nola.ui.components.disclosureTween(hasReasoning),
        label = "canonicalActivitySurfaceBg",
    )
    val surfaceBorder by androidx.compose.animation.animateColorAsState(
        targetValue = if (reasoningOnly && !expanded) Color.Transparent else NolaColors.hairlineBorder,
        animationSpec = com.nola.ui.components.disclosureTween(hasReasoning),
        label = "canonicalActivitySurfaceBorder",
    )
    val horizontalPad by androidx.compose.animation.core.animateDpAsState(
        targetValue = if (reasoningOnly && !expanded) 2.dp else 12.dp,
        animationSpec = com.nola.ui.components.disclosureTween(hasReasoning),
        label = "canonicalActivityHorizontalPad",
    )
    val containerModifier = Modifier.fillMaxWidth().clip(cardShape)
        .background(surfaceBg, cardShape)
        .border(0.75.dp, surfaceBorder, cardShape)
        .padding(horizontal = horizontalPad, vertical = 0.dp)
    val shimmerAlpha by rememberInfiniteTransition(label = "thinkingShimmer").animateFloat(
        initialValue = 0.55f, targetValue = 1.0f,
        animationSpec = infiniteRepeatable(tween(1200, easing = LinearEasing), RepeatMode.Reverse),
        label = "thinkingShimmerAlpha",
    )
    Column(containerModifier) {
        Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).clickable(role = Role.Button) { onChoicesChanged(choices.expanded(parts, !expanded)) }, verticalAlignment = Alignment.CenterVertically) {
            androidx.compose.animation.AnimatedContent(
                targetState = isLive,
                transitionSpec = { androidx.compose.animation.fadeIn(tween(180)) togetherWith androidx.compose.animation.fadeOut(tween(150)) using androidx.compose.animation.SizeTransform(clip = false) },
                label = "canonicalActivityStatusIcon",
            ) { live ->
                Box(Modifier.size(16.dp), contentAlignment = Alignment.Center) {
                    if (live) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.primary, trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.25f))
                    else Icon(Icons.Filled.AutoAwesome, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.85f))
                }
            }
            Spacer(Modifier.width(8.dp))
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                androidx.compose.animation.AnimatedContent(
                    targetState = collapsedStageLabel,
                    transitionSpec = {
                        androidx.compose.animation.fadeIn(tween(200)) togetherWith androidx.compose.animation.fadeOut(tween(150)) using androidx.compose.animation.SizeTransform(clip = false)
                    },
                    label = "canonicalActivityNarrative",
                ) { narrative ->
                    Text(narrative, style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"),
                        color = when { isActivelyThinking -> MaterialTheme.colorScheme.onSurface.copy(alpha = shimmerAlpha); isLive -> MaterialTheme.colorScheme.onSurface; else -> MaterialTheme.colorScheme.onSurfaceVariant },
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (!liveThinkingSuffix.isNullOrBlank()) {
                    Text(" · $liveThinkingSuffix", style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.78f),
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                }
            }
            if (!isLive && steps.size > 1) {
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.execution_steps_count, steps.size), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.clip(RoundedCornerShape(999.dp)).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f)).padding(horizontal = 7.dp, vertical = 2.dp),
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Spacer(Modifier.width(4.dp))
            NolaDisclosureChevron(expanded, reasoning = hasReasoning)
        }
        AnimatedVisibility(latestLiveThinkingSummary != null && !expanded, enter = nolaDisclosureEnter(reasoning = true), exit = nolaDisclosureExit(reasoning = true)) {
            val rawSummary = latestLiveThinkingSummary.orEmpty()
            val previewText = remember(rawSummary.length) { cleanLiveThinkingPreview(tailForLiveThinking(rawSummary)) }
            val topMaskAlpha by animateFloatAsState(if (rawSummary.length > 110 || previewText.count { it == '\n' } >= 3) 0f else 1f, tween(200), label = "thinkingTopMaskAlpha")
            val previewAlpha by animateFloatAsState(if (isActivelyThinking) 1f else 0.55f, tween(200), label = "thinkingPreviewAlpha")
            val previewScroll = rememberScrollState()
            LaunchedEffect(rawSummary.length) { if (!previewScroll.isScrollInProgress) previewScroll.scrollTo(previewScroll.maxValue) }
            Row(Modifier.fillMaxWidth().height(74.dp).padding(start = 6.dp, top = 2.dp, bottom = 6.dp).alpha(previewAlpha)) {
                Box(Modifier.width(2.dp).fillMaxHeight().background(NolaColors.hairlineBorder))
                Spacer(Modifier.width(10.dp))
                Box(Modifier.weight(1f).fillMaxHeight().graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
                    drawContent()
                    if (topMaskAlpha < 0.99f) drawRect(Brush.verticalGradient(0f to Color.Black.copy(alpha = topMaskAlpha), 0.3f to Color.Black, 1f to Color.Black), blendMode = BlendMode.DstIn)
                }.verticalScroll(previewScroll)) {
                    Text(previewText, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.9f), modifier = Modifier.padding(top = 4.dp, bottom = 2.dp))
                }
            }
        }
        AnimatedVisibility(expanded, enter = nolaDisclosureEnter(reasoning = hasReasoning), exit = nolaDisclosureExit(reasoning = hasReasoning)) {
            Column(Modifier.padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val showStageHeaders = stageGroups.size > 1 || visible.any { it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction }
                stageGroups.forEachIndexed { groupIndex, group ->
                    key("${group.stage.name}:$groupIndex:${group.parts.first().partId}") {
                        if (showStageHeaders) Row(Modifier.fillMaxWidth().padding(top = if (groupIndex == 0) 2.dp else 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(stringResource(group.stage.headerLabelResId()), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary.copy(alpha = 0.88f))
                            if (group.parts.size > 1) Text("· ${group.parts.size}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        group.parts.forEach { part ->
                            key(part.partId) {
                                when (part) {
                                    is ConversationProjectionV1.Part.Reasoning -> ThinkingBody(
                                        part.summary.orEmpty(),
                                        Modifier.testTag("assistant.reasoning.block").semantics { this[ThinkingBodyVisibleCharactersKey] = part.summary.orEmpty().length },
                                        finished = reasoningIsFinished(part.state, isLive),
                                    )
                                    is ConversationProjectionV1.Part.Compaction -> CanonicalCompactionPillRow(part.summary.ifBlank { stringResource(R.string.execution_stage_compacting_header) }, false)
                                    is ConversationProjectionV1.Part.Tool -> if (AndroidExecutionStage.classifyTool(part.capabilityId) == AndroidExecutionStage.COMPACTING) {
                                        val facts = part.cardFacts()
                                        val running = resolveToolStatusVisualKind(facts.state) == ToolStatusVisualKind.Running
                                        CanonicalCompactionPillRow(facts.summary?.takeIf { it.isNotBlank() } ?: stringResource(if (running) R.string.execution_stage_compacting_live else R.string.execution_stage_compacting_header), running)
                                    } else CanonicalActivityRow(part, part.partId in choices.detailsPartIds, { onChoicesChanged(choices.details(parts, part.partId, it)) }, onReadText)
                                    else -> Unit
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CanonicalCompactionPillRow(label: String, isRunning: Boolean) {
    val pillShape = RoundedCornerShape(999.dp)
    Row(
        Modifier.fillMaxWidth().clip(pillShape)
            .background(MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.28f), pillShape)
            .border(0.5.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.22f), pillShape)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (isRunning) CircularProgressIndicator(
            Modifier.size(13.dp), strokeWidth = 1.75.dp, color = MaterialTheme.colorScheme.primary,
            trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.25f),
        ) else Icon(Icons.Filled.CheckCircle, null, Modifier.size(14.dp), tint = NolaColors.success)
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

internal fun formatToolJsonPayload(element: JsonElement): String = when (element) {
    is JsonNull -> ""
    is JsonPrimitive -> if (element.isString) element.content else element.toString()
    else -> runCatching { prettyToolJson.encodeToString(JsonElement.serializer(), element) }.getOrElse { element.toString() }
}

internal fun formatCanonicalErrorMessage(code: String, displayKey: String?, fallback: String): String {
    fun humanize(raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return ""
        if (trimmed.any { it.isWhitespace() }) return trimmed
        return trimmed.substringAfterLast('.').replace('_', ' ').replace('-', ' ').trim()
            .replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }
    }
    return displayKey?.let(::humanize).orEmpty().ifBlank { humanize(code) }.ifBlank { fallback }
}

/** Error parts expose typed code/display-key facts and surface a readable summary directly. */
@Composable
internal fun CanonicalErrorPart(
    part: ConversationProjectionV1.Part.Error,
    onReadText: (CanonicalPartTextSnapshot) -> Unit,
    partialAnswer: Boolean = false,
) {
    var details by remember(part.partId, part.code, part.displayKey) { mutableStateOf(false) }
    val headline = if (part.code == "run_failed") {
        stringResource(if (partialAnswer) R.string.chat_response_failed else R.string.chat_response_failed_empty)
    } else formatCanonicalErrorMessage(part.code, part.displayKey, stringResource(R.string.canonical_part_error))
    Column(Modifier.fillMaxWidth().testTag("chat.error.${part.partId}"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(headline, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
        NolaDisclosureBar(stringResource(if (details) R.string.canonical_hide_details else R.string.canonical_details), details, onToggle = { details = !details })
        if (details) {
            Fact(part.partId, CanonicalPartReadField.ErrorIdentity, onReadText, stringResource(R.string.canonical_identity), part.partId)
            val summaryText = listOfNotNull(part.code.takeIf { it.isNotBlank() }, part.displayKey?.takeIf { it.isNotBlank() }).joinToString(" · ")
            if (summaryText.isNotEmpty()) Fact(part.partId, CanonicalPartReadField.ErrorMetadata, onReadText, stringResource(R.string.canonical_preview), summaryText)
        }
    }
}

@Composable
private fun CanonicalActivityRow(
    part: ConversationProjectionV1.Part.Tool,
    details: Boolean,
    onDetailsChanged: (Boolean) -> Unit,
    onReadText: (CanonicalPartTextSnapshot) -> Unit,
) {
    val facts = part.cardFacts()
    val visualKind = resolveToolStatusVisualKind(facts.state)
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) { onDetailsChanged(!details) },
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            ToolStatusVisualIcon(visualKind, size = 16.dp, spinnerSize = 16.dp, includeNeutral = true)
            Text(hostToolDisplayName(facts.capabilityId, facts.title), Modifier.weight(1f),
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"), maxLines = 2, overflow = TextOverflow.Ellipsis)
            ActivityStateBadge(facts.state)
            NolaDisclosureChevron(details, Modifier.size(18.dp), reasoning = true)
        }
        facts.summary?.takeIf { it.isNotBlank() }?.let { summary ->
            Text(summary, Modifier.padding(start = 24.dp), style = MaterialTheme.typography.bodySmall,
                maxLines = if (details) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
                color = if (visualKind == ToolStatusVisualKind.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (facts.artifacts.isNotEmpty()) Column(Modifier.padding(start = 24.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            facts.artifacts.forEach { ArtifactCard(it) }
        }
        AnimatedVisibility(details, Modifier.padding(start = 24.dp), nolaDisclosureEnter(reasoning = true), nolaDisclosureExit(reasoning = true)) {
            var showRawDetails by remember(part.partId) { mutableStateOf(false) }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val result = facts.result?.let(::formatToolJsonPayload).orEmpty()
                val output = result.ifBlank { facts.preview.orEmpty() }
                ToolPayloadPanel(output, formatToolJsonPayload(facts.input), visualKind == ToolStatusVisualKind.Failed) { input, label, text ->
                    val field = when {
                        input -> CanonicalPartReadField.ToolInput
                        result.isBlank() -> CanonicalPartReadField.ToolPreview
                        else -> CanonicalPartReadField.ToolResult
                    }
                    onReadText(CanonicalPartTextSnapshot(part.partId, field, label, text, true))
                }
                listOfNotNull(facts.origin.providerTitle, facts.origin.namespace).joinToString(" · ").takeIf { it.isNotEmpty() }?.let {
                    Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                facts.permission?.let { p ->
                    Fact(part.partId, CanonicalPartReadField.ToolPermission, onReadText, stringResource(R.string.canonical_permission_record),
                        listOfNotNull(p.rationale, p.permissionDomain, p.decision).joinToString(" · "))
                }
                facts.preview?.takeIf { it != output }?.let {
                    Fact(part.partId, CanonicalPartReadField.ToolPreview, onReadText, stringResource(R.string.canonical_preview), it, code = true)
                }
                facts.startedAtMs?.let { Fact(part.partId, CanonicalPartReadField.ToolStarted, onReadText, stringResource(R.string.canonical_started), formatTimestamp(it)) }
                facts.finishedAtMs?.let { Fact(part.partId, CanonicalPartReadField.ToolFinished, onReadText, stringResource(R.string.canonical_finished), formatTimestamp(it)) }
                NolaDisclosureBar(stringResource(R.string.canonical_raw_details), showRawDetails, onToggle = { showRawDetails = !showRawDetails })
                AnimatedVisibility(showRawDetails, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(listOfNotNull(facts.capabilityId, facts.origin.providerTitle, facts.origin.namespace).joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Fact(part.partId, CanonicalPartReadField.ToolOrigin, onReadText, stringResource(R.string.canonical_origin),
                            listOfNotNull(facts.origin.kind, facts.origin.providerId, facts.origin.providerTitle, facts.origin.namespace).joinToString(" · "))
                        facts.permission?.let { Fact(part.partId, CanonicalPartReadField.ToolPermissionIdentity, onReadText, stringResource(R.string.canonical_permission_record), it.requestId) }
                        facts.fullOutput?.let { o ->
                            Fact(part.partId, CanonicalPartReadField.ToolOutputOwner, onReadText, stringResource(R.string.canonical_retained_output),
                                listOf(o.messageId, o.partId, o.toolCallId).joinToString(" · "))
                        }
                    }
                }
            }
        }
    }
}

private fun formatTimestamp(ms: ULong): String =
    DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.MEDIUM)
        .format(Date(ms.coerceAtMost(Long.MAX_VALUE.toULong()).toLong()))

@Composable
internal fun CanonicalSourceCards(parts: List<ConversationProjectionV1.Part>, onReadText: (CanonicalPartTextSnapshot) -> Unit) {
    val context = LocalContext.current
    val references = canonicalBibliography(parts)
    var expanded by remember(parts.firstOrNull()?.partId) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (references.isNotEmpty()) Text(
            "${stringResource(R.string.chat_sources_title)} ${references.size}",
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        references.take(if (expanded) references.size else 3).forEachIndexed { index, (part, facts) ->
            key(part.partId) {
                var details by remember(part.partId) { mutableStateOf(false) }
                AnswerSourceRowCard(
                    index = index, title = facts.title, uri = facts.uri,
                    onClick = { openAnswerSource(context, AnswerSource(facts.identity, facts.sourceId, facts.title, facts.uri, facts.mimeType)) },
                    trailing = {
                        IconButton(onClick = { details = true }, modifier = Modifier.size(38.dp)) {
                            Icon(Icons.Filled.Info, stringResource(R.string.canonical_details), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                        }
                    },
                )
                if (details) NolaAlertDialog(
                    onDismissRequest = { details = false }, title = { Text(facts.title) },
                    text = {
                        SelectionContainer {
                            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(facts.uri, style = MaterialTheme.typography.bodySmall)
                                facts.location?.let { Text(listOfNotNull(it.section, it.page?.let { p -> "p. $p" }, it.lineStart?.let { s -> "L$s–${it.lineEnd ?: s}" }).joinToString(" · ")) }
                                facts.snippet?.let { Text(it) }
                                facts.evidence?.usage?.let { Text(listOfNotNull(it.title, it.source, it.observedAt).joinToString(" · ")) }
                            }
                        }
                    },
                    confirmButton = { TextButton(onClick = { details = false }) { Text(stringResource(R.string.common_done)) } },
                )
            }
        }
        if (references.size > 3) TextButton(onClick = { expanded = !expanded }, modifier = Modifier.testTag("chat.sources.toggle")) {
            Text(stringResource(if (expanded) R.string.chat_sources_fewer else R.string.chat_sources_all),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        parts.filterIsInstance<ConversationProjectionV1.Part.Attachment>().forEach { part ->
            key(part.partId) { PartCard { ArtifactCard(PartArtifact(part.uri, part.name, part.mimeType, part.operation)) } }
        }
    }
}

internal enum class ToolStatusVisualKind { Running, Completed, Failed, Waiting, Neutral }

internal fun resolveToolStatusVisualKind(state: ConversationProjectionV1.ActivityState): ToolStatusVisualKind = when (state) {
    ConversationProjectionV1.ActivityState.Running, ConversationProjectionV1.ActivityState.Pending -> ToolStatusVisualKind.Running
    ConversationProjectionV1.ActivityState.Completed -> ToolStatusVisualKind.Completed
    ConversationProjectionV1.ActivityState.Failed -> ToolStatusVisualKind.Failed
    ConversationProjectionV1.ActivityState.WaitingForPermission, ConversationProjectionV1.ActivityState.WaitingForInput -> ToolStatusVisualKind.Waiting
    ConversationProjectionV1.ActivityState.Sealed, ConversationProjectionV1.ActivityState.Cancelled -> ToolStatusVisualKind.Neutral
}

@Composable
private fun ToolStatusVisualKind.tintColor(): Color = when (this) {
    ToolStatusVisualKind.Completed -> NolaColors.success
    ToolStatusVisualKind.Failed -> MaterialTheme.colorScheme.error
    ToolStatusVisualKind.Waiting -> NolaColors.warning
    ToolStatusVisualKind.Running -> MaterialTheme.colorScheme.primary
    ToolStatusVisualKind.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
}

@Composable
private fun ToolStatusVisualIcon(visualKind: ToolStatusVisualKind, size: Dp, spinnerSize: Dp = size, includeNeutral: Boolean = false) {
    val color = visualKind.tintColor()
    val icon = when (visualKind) {
        ToolStatusVisualKind.Running -> {
            CircularProgressIndicator(
                Modifier.size(spinnerSize), strokeWidth = 2.dp, color = color,
                trackColor = (if (includeNeutral) MaterialTheme.colorScheme.onSurfaceVariant else color).copy(alpha = 0.25f),
            )
            return
        }
        ToolStatusVisualKind.Completed -> Icons.Filled.CheckCircle
        ToolStatusVisualKind.Failed -> Icons.Filled.Error
        ToolStatusVisualKind.Waiting -> Icons.Filled.Warning
        ToolStatusVisualKind.Neutral -> if (includeNeutral) Icons.Filled.Info else return
    }
    Icon(icon, contentDescription = null, modifier = Modifier.size(size), tint = color)
}

@Composable
internal fun ActivityStateBadge(state: ConversationProjectionV1.ActivityState) {
    val label = stringResource(when (state) {
        ConversationProjectionV1.ActivityState.Pending -> R.string.canonical_pending
        ConversationProjectionV1.ActivityState.Running -> R.string.canonical_running
        ConversationProjectionV1.ActivityState.WaitingForPermission -> R.string.canonical_waiting_permission
        ConversationProjectionV1.ActivityState.WaitingForInput -> R.string.canonical_waiting_input
        ConversationProjectionV1.ActivityState.Completed -> R.string.canonical_completed
        ConversationProjectionV1.ActivityState.Sealed -> R.string.canonical_sealed
        ConversationProjectionV1.ActivityState.Cancelled -> R.string.canonical_cancelled
        ConversationProjectionV1.ActivityState.Failed -> R.string.canonical_failed
    })
    val visualKind = resolveToolStatusVisualKind(state)
    val color = visualKind.tintColor()
    Row(
        Modifier.widthIn(max = 180.dp).clip(RoundedCornerShape(6.dp)).background(color.copy(alpha = 0.14f))
            .padding(horizontal = 7.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        ToolStatusVisualIcon(visualKind, size = 12.dp, spinnerSize = 11.dp)
        Text(label, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

internal data class AndroidInlinePreviewRequest(val uri: String, val mimeType: String?, val title: String)

internal val LocalAndroidAttachmentPreview = staticCompositionLocalOf<((AndroidInlinePreviewRequest) -> Unit)?> { null }
internal typealias NolaImageLoader = suspend (uri: String, artifactId: String?) -> ByteArray?
internal val LocalNolaImageLoader = staticCompositionLocalOf<NolaImageLoader?> { null }

internal fun canPreviewAttachmentUri(uriString: String): Boolean {
    val trimmed = uriString.trim()
    return trimmed.isNotEmpty() && (isExternalAnswerSource(trimmed) || trimmed.startsWith("data:image/", true) ||
        trimmed.startsWith("content://", true) || trimmed.startsWith("file:", true) || trimmed.startsWith("/"))
}

internal fun openAttachmentPreview(context: Context, uriString: String, mimeType: String?, title: String) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return
    if (isExternalAnswerSource(trimmed)) {
        openAnswerSource(context, AnswerSource(trimmed, trimmed, title, trimmed, mimeType))
        return
    }
    runCatching {
        val targetUri: Uri = when {
            trimmed.startsWith("content://", true) -> Uri.parse(trimmed)
            trimmed.startsWith("file:", true) || trimmed.startsWith("/") -> {
                val path = localFilePathFromUri(trimmed) ?: return@runCatching
                FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", File(path))
            }
            else -> return@runCatching
        }
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(targetUri, mimeType?.takeIf { it.isNotBlank() } ?: "*/*")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        context.startActivity(Intent.createChooser(intent, title))
    }.onFailure { error ->
        val message = runCatching { context.getString(R.string.chat_attachment_open_failed) }.getOrNull()?.takeIf { it.isNotBlank() }
            ?: error.localizedMessage?.takeIf { it.isNotBlank() } ?: error.javaClass.simpleName
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
    }
}

internal enum class AttachmentPreviewTarget { InlineInspector, ExternalBrowser, Unsupported }

internal fun resolveAttachmentPreviewTarget(uriString: String, hasInlineInspector: Boolean = true): AttachmentPreviewTarget {
    val trimmed = uriString.trim()
    if (!canPreviewAttachmentUri(trimmed)) return AttachmentPreviewTarget.Unsupported
    if (isExternalAnswerSource(trimmed)) return AttachmentPreviewTarget.ExternalBrowser
    return if (hasInlineInspector) AttachmentPreviewTarget.InlineInspector else AttachmentPreviewTarget.ExternalBrowser
}

internal const val ARTIFACT_IMAGE_MAX_BYTES = 16 * 1024 * 1024
internal const val ARTIFACT_TEXT_PREVIEW_MAX_BYTES = 128 * 1024
internal const val ARTIFACT_TEXT_TRUNCATION_NOTICE = "\n\n… [truncated at 128 KB]"

internal fun isImagePreviewUri(uriString: String, mimeType: String?): Boolean {
    if (mimeType?.trim()?.lowercase(Locale.ROOT)?.startsWith("image/") == true) return true
    val trimmed = uriString.trim()
    if (trimmed.startsWith("data:image/", true)) return true
    val lowerUri = trimmed.lowercase(Locale.ROOT).substringBefore('?').substringBefore('#')
    return IMAGE_EXTENSIONS.any { lowerUri.endsWith(it) }
}

internal fun isImageArtifact(artifact: PartArtifact): Boolean = isImagePreviewUri(artifact.uri, artifact.mimeType)

private fun localFilePathFromUri(uriString: String): String? {
    val trimmed = uriString.trim()
    if (trimmed.startsWith("/")) return trimmed
    if (!trimmed.startsWith("file:", true)) return null
    return runCatching { java.net.URI(trimmed).path }.getOrNull()?.takeIf { it.isNotBlank() }
        ?: runCatching { Uri.parse(trimmed).path }.getOrNull()?.takeIf { it.isNotBlank() }
        ?: trimmed.removePrefix("file://").removePrefix("file:").substringBefore('?').substringBefore('#').takeIf { it.isNotBlank() }
}

private fun <T> withLocalAttachmentStream(context: Context?, trimmed: String, maxFileBytes: Long? = null, read: (InputStream) -> T): T? = when {
    trimmed.startsWith("content://", true) -> context?.contentResolver?.openInputStream(Uri.parse(trimmed))?.use(read)
    trimmed.startsWith("file:", true) || trimmed.startsWith("/") -> {
        val file = localFilePathFromUri(trimmed)?.let(::File)
        if (file == null || !file.isFile || (maxFileBytes != null && file.length() > maxFileBytes)) null else file.inputStream().use(read)
    }
    else -> null
}

private fun readBoundedStream(stream: InputStream, maxBytes: Int, failOnOverflow: Boolean): Pair<ByteArray, Boolean>? {
    val output = ByteArrayOutputStream()
    val buffer = ByteArray(8 * 1024)
    var total = 0
    while (true) {
        val remaining = maxBytes - total
        if (remaining <= 0) {
            val hasMore = stream.read() >= 0
            return if (hasMore && failOnOverflow) null else output.toByteArray() to hasMore
        }
        val read = stream.read(buffer, 0, minOf(buffer.size, remaining))
        if (read < 0) return output.toByteArray() to false
        output.write(buffer, 0, read)
        total += read
    }
}

internal fun decodeDataImageBytes(uriString: String, maxBytes: Int = ARTIFACT_IMAGE_MAX_BYTES): ByteArray? {
    val trimmed = uriString.trim()
    if (!trimmed.startsWith("data:image/", true)) return null
    val comma = trimmed.indexOf(',').takeIf { it > 0 } ?: return null
    if (!trimmed.substring(0, comma).contains(";base64", true)) return null
    val payload = trimmed.substring(comma + 1).trim()
    if (payload.isEmpty() || payload.length > (maxBytes * 4L / 3L) + 16L) return null
    return runCatching { Base64.decode(payload, Base64.DEFAULT).takeIf { it.isNotEmpty() && it.size <= maxBytes } }.getOrNull()
}

internal fun readLocalImageBytes(context: Context?, uriString: String, maxBytes: Int = ARTIFACT_IMAGE_MAX_BYTES): ByteArray? {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return null
    decodeDataImageBytes(trimmed, maxBytes)?.let { return it }
    return runCatching {
        withLocalAttachmentStream(context, trimmed, maxBytes.toLong()) { readBoundedStream(it, maxBytes, failOnOverflow = true)?.first }
    }.getOrNull()
}

internal fun decodeDownsampledBitmap(bytes: ByteArray, maxDimensionPx: Int = 2048): Bitmap? {
    if (bytes.isEmpty()) return null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sampleSize = 1
    while (bounds.outWidth / sampleSize > maxDimensionPx || bounds.outHeight / sampleSize > maxDimensionPx) sampleSize *= 2
    return runCatching {
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sampleSize })
    }.getOrNull()
}

internal suspend fun loadArtifactImageBytes(
    context: Context, uriString: String, imageLoader: NolaImageLoader? = null, artifactId: String? = null,
): ByteArray? = withContext(Dispatchers.IO) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return@withContext null
    runCatching { imageLoader?.invoke(trimmed, artifactId) ?: readLocalImageBytes(context, trimmed, ARTIFACT_IMAGE_MAX_BYTES) }.getOrNull()
}

internal suspend fun loadArtifactImageBitmap(
    context: Context, uriString: String, imageLoader: NolaImageLoader? = null, artifactId: String? = null, maxDimensionPx: Int = 2048,
): Bitmap? = withContext(Dispatchers.IO) {
    val cacheKey = "artifact|${uriString.trim()}|${artifactId.orEmpty()}|$maxDimensionPx"
    NolaBitmapLruCache.get(cacheKey)?.let { return@withContext it }
    val bytes = loadArtifactImageBytes(context, uriString, imageLoader, artifactId) ?: return@withContext null
    decodeDownsampledBitmap(bytes, maxDimensionPx)?.also { NolaBitmapLruCache.put(cacheKey, it) }
}

private val IMAGE_ACTION_LABELS: Map<String, Array<String>> = mapOf(
    // Order: [en, zh-Hans, zh-Hant, ja, ko, de, es, fr, ru]
    "photos" to arrayOf("Photos", "照片", "相片", "写真", "사진", "Fotos", "Fotos", "Photos", "Фото"),
    "share" to arrayOf("Share", "分享", "分享", "共有", "공유", "Teilen", "Compartir", "Partager", "Поделиться"),
    "saved" to arrayOf("Saved to gallery", "已保存到相册", "已儲存至相簿", "写真に保存しました", "갤러리에 저장됨", "In Galerie gespeichert", "Guardado en la galería", "Enregistré dans la galerie", "Сохранено в галерею"),
    "save_failed" to arrayOf("Could not save image", "无法保存图片", "無法儲存圖片", "画像を保存できませんでした", "이미지를 저장할 수 없습니다", "Bild konnte nicht gespeichert werden", "No se pudo guardar la imagen", "Impossible d'enregistrer l'image", "Не удалось сохранить изображение"),
    "share_failed" to arrayOf("Could not share image", "无法分享图片", "無法分享圖片", "画像を共有できませんでした", "이미지를 공유할 수 없습니다", "Bild konnte nicht geteilt werden", "No se pudo compartir la imagen", "Impossible de partager l'image", "Не удалось поделиться изображением"),
    "load_failed" to arrayOf("Failed to load image. Tap to retry", "图片加载失败，点击重试", "圖片載入失敗，點擊重試", "画像を読み込めませんでした。タップして再試行", "이미지를 불러올 수 없습니다. 탭하여 다시 시도", "Bild konnte nicht geladen werden. Tippen zum Wiederholen", "Error al cargar la imagen. Toca para reintentar", "Échec du chargement de l'image. Appuyer pour réessayer", "Не удалось загрузить изображение. Нажмите для повтора"),
)

internal fun nolaImageActionLabel(key: String): String {
    val row = IMAGE_ACTION_LABELS[key] ?: return key
    val locale = Locale.getDefault()
    val idx = when (locale.language.lowercase(Locale.ROOT)) {
        "zh" -> if (locale.script.equals("Hant", true) || locale.country.uppercase(Locale.ROOT) in setOf("TW", "HK", "MO")) 2 else 1
        "ja" -> 3; "ko" -> 4; "de" -> 5; "es" -> 6; "fr" -> 7; "ru" -> 8; else -> 0
    }
    return row[idx]
}

private fun imageExtensionAndMime(title: String, mimeType: String?, rawBytes: ByteArray?): Pair<String, String> {
    mimeType?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.startsWith("image/") }?.let { m ->
        val ext = when {
            m.contains("jpeg") || m.contains("jpg") -> "jpg"
            m.contains("webp") -> "webp"
            m.contains("gif") -> "gif"
            else -> "png"
        }
        return ext to m
    }
    if (rawBytes != null && rawBytes.size >= 12) {
        if (rawBytes[0] == 0xFF.toByte() && rawBytes[1] == 0xD8.toByte()) return "jpg" to "image/jpeg"
        if (rawBytes[0] == 0x52.toByte() && rawBytes[1] == 0x49.toByte() && rawBytes[2] == 0x46.toByte() &&
            rawBytes[8] == 0x57.toByte() && rawBytes[9] == 0x45.toByte() && rawBytes[10] == 0x42.toByte() && rawBytes[11] == 0x50.toByte()
        ) return "webp" to "image/webp"
        if (rawBytes[0] == 0x47.toByte() && rawBytes[1] == 0x49.toByte() && rawBytes[2] == 0x46.toByte()) return "gif" to "image/gif"
    }
    val lower = title.lowercase(Locale.ROOT)
    return when {
        lower.endsWith(".jpg") || lower.endsWith(".jpeg") -> "jpg" to "image/jpeg"
        lower.endsWith(".webp") -> "webp" to "image/webp"
        lower.endsWith(".gif") -> "gif" to "image/gif"
        else -> "png" to "image/png"
    }
}

private fun sanitizeImageFileName(title: String, ext: String): String {
    val base = title.trim().substringAfterLast('/').substringBeforeLast('.')
        .replace(IMAGE_FILENAME_SANITIZE_REGEX, "_").trim('_', '.').take(48)
        .ifEmpty { "nola_image_${System.currentTimeMillis()}" }
    return "$base.$ext"
}

private fun resolveImagePayload(bitmap: Bitmap, rawBytes: ByteArray?, title: String, mimeType: String?): Triple<String, String, ByteArray> {
    val (ext, resolvedMime) = imageExtensionAndMime(title, mimeType, rawBytes)
    val hasRaw = rawBytes != null && rawBytes.isNotEmpty()
    val bytes = if (hasRaw) rawBytes!! else ByteArrayOutputStream().use {
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, it); it.toByteArray()
    }
    return Triple(sanitizeImageFileName(title, if (hasRaw) ext else "png"), if (hasRaw) resolvedMime else "image/png", bytes)
}

private suspend fun saveImageToGallery(context: Context, bitmap: Bitmap, rawBytes: ByteArray?, title: String, mimeType: String?): Boolean = withContext(Dispatchers.IO) {
    runCatching {
        val (finalName, finalMime, encodedBytes) = resolveImagePayload(bitmap, rawBytes, title, mimeType)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, finalName); put(MediaStore.Images.Media.MIME_TYPE, finalMime)
                put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Nola"); put(MediaStore.Images.Media.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) ?: return@runCatching false
            try {
                resolver.openOutputStream(uri)?.use { it.write(encodedBytes); it.flush() } ?: return@runCatching false
                values.clear(); values.put(MediaStore.Images.Media.IS_PENDING, 0); resolver.update(uri, values, null, null); true
            } catch (e: Throwable) { resolver.delete(uri, null, null); throw e }
        } else {
            @Suppress("DEPRECATION")
            val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_PICTURES), "Nola").apply { mkdirs() }
            val outFile = File(dir, finalName).apply { outputStream().use { it.write(encodedBytes); it.flush() } }
            @Suppress("DEPRECATION") MediaStore.Images.Media.insertImage(context.contentResolver, outFile.absolutePath, finalName, null); true
        }
    }.getOrDefault(false)
}

private suspend fun shareImageViaFileProvider(context: Context, bitmap: Bitmap, rawBytes: ByteArray?, title: String, mimeType: String?): Boolean = withContext(Dispatchers.IO) {
    runCatching {
        val (finalName, finalMime, bytes) = resolveImagePayload(bitmap, rawBytes, title, mimeType)
        val file = File(File(context.cacheDir, "shared-images").apply { mkdirs() }, finalName).apply { outputStream().use { it.write(bytes); it.flush() } }
        val contentUri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
        val chooser = Intent.createChooser(Intent(Intent.ACTION_SEND).apply {
            type = finalMime; putExtra(Intent.EXTRA_STREAM, contentUri); addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }, nolaImageActionLabel("share")).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
        withContext(Dispatchers.Main) { context.startActivity(chooser) }; true
    }.getOrDefault(false)
}

@Composable
private fun LightboxCircleButton(enabled: Boolean = true, onClick: () -> Unit, content: @Composable () -> Unit) {
    IconButton(
        enabled = enabled, onClick = onClick,
        modifier = Modifier.size(40.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.45f)),
        content = content,
    )
}

@Composable
internal fun NolaFullscreenImageLightbox(
    bitmap: Bitmap,
    rawBytes: ByteArray? = null,
    title: String = "",
    mimeType: String? = null,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var scale by remember { mutableStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var saving by remember { mutableStateOf(false) }

    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.94f))) {
            Image(
                bitmap.asImageBitmap(), title.ifBlank { null }, contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize()
                    .pointerInput(Unit) { detectTapGestures(onDoubleTap = { if (scale > 1.05f) { scale = 1f; offset = Offset.Zero } else scale = 2.5f }) }
                    .pointerInput(Unit) {
                        detectTransformGestures { _, pan, zoom, _ ->
                            val next = (scale * zoom).coerceIn(1f, 5f); scale = next
                            offset = if (next <= 1.01f) Offset.Zero else (1000f * (next - 1f)).let { max -> Offset((offset.x + pan.x).coerceIn(-max, max), (offset.y + pan.y).coerceIn(-max, max)) }
                        }
                    }
                    .graphicsLayer(scaleX = scale, scaleY = scale, translationX = offset.x, translationY = offset.y),
            )
            Row(
                Modifier.fillMaxWidth().align(Alignment.TopCenter)
                    .background(Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.72f), Color.Transparent)))
                    .statusBarsPadding().padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(title, color = Color.White, style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                LightboxCircleButton(enabled = !saving, onClick = {
                    saving = true
                    scope.launch {
                        val ok = saveImageToGallery(context, bitmap, rawBytes, title, mimeType); saving = false
                        Toast.makeText(context, nolaImageActionLabel(if (ok) "saved" else "save_failed"), Toast.LENGTH_SHORT).show()
                    }
                }) { if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Color.White) else Icon(Icons.Filled.Download, stringResource(R.string.common_save), tint = Color.White) }
                LightboxCircleButton(onClick = {
                    scope.launch { if (!shareImageViaFileProvider(context, bitmap, rawBytes, title, mimeType)) Toast.makeText(context, nolaImageActionLabel("share_failed"), Toast.LENGTH_SHORT).show() }
                }) { Icon(Icons.Filled.Share, nolaImageActionLabel("share"), tint = Color.White) }
                LightboxCircleButton(onClick = onDismiss) { Icon(Icons.Filled.Close, stringResource(R.string.common_close), tint = Color.White) }
            }
        }
    }
}

private fun looksLikeBinaryPayload(bytes: ByteArray): Boolean = bytes.isNotEmpty() && (
    (bytes.size >= PNG_MAGIC.size && PNG_MAGIC.indices.all { bytes[it] == PNG_MAGIC[it] }) ||
        (bytes.size >= PDF_MAGIC.size && PDF_MAGIC.indices.all { bytes[it] == PDF_MAGIC[it] }) ||
        (0 until minOf(bytes.size, 8 * 1024)).any { bytes[it] == 0.toByte() }
    )

private fun trimTrailingIncompleteUtf8Sequence(bytes: ByteArray): ByteArray {
    if (bytes.isEmpty()) return bytes
    var end = bytes.size
    var continuationCount = 0
    while (end > 0 && continuationCount < 4) {
        val b = bytes[end - 1].toInt() and 0xFF
        if ((b and 0xC0) == 0x80) { continuationCount++; end--; continue }
        val expected = when {
            (b and 0x80) == 0 -> 1; (b and 0xE0) == 0xC0 -> 2; (b and 0xF0) == 0xE0 -> 3; (b and 0xF8) == 0xF0 -> 4
            else -> return bytes.copyOf(end - 1)
        }
        return if (continuationCount + 1 < expected) bytes.copyOf(end - 1) else bytes
    }
    return bytes.copyOf(end)
}

internal suspend fun loadAttachmentPreviewText(context: Context?, uriString: String, mimeType: String?): String? = withContext(Dispatchers.IO) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty() || isImagePreviewUri(trimmed, mimeType)) return@withContext null
    val mime = mimeType?.trim()?.lowercase(Locale.ROOT).orEmpty()
    val lowerUri = trimmed.lowercase(Locale.ROOT).substringBefore('?').substringBefore('#')
    val looksText = mime.startsWith("text/") || mime.contains("json") || mime.contains("xml") ||
        mime.contains("yaml") || mime.contains("javascript") || TEXT_EXTENSIONS.any { lowerUri.endsWith(it) }
    if (!looksText) return@withContext null
    runCatching {
        val (rawBytes, truncated) = withLocalAttachmentStream(context, trimmed) {
            readBoundedStream(it, ARTIFACT_TEXT_PREVIEW_MAX_BYTES, failOnOverflow = false)
        } ?: return@runCatching null
        if (looksLikeBinaryPayload(rawBytes)) return@runCatching null
        val decoded = (if (truncated) trimTrailingIncompleteUtf8Sequence(rawBytes) else rawBytes).toString(Charsets.UTF_8)
        if (truncated) decoded + (context?.getString(R.string.chat_artifact_text_truncated) ?: ARTIFACT_TEXT_TRUNCATION_NOTICE) else decoded
    }.getOrNull()
}

@Composable
private fun ArtifactCard(artifact: PartArtifact) {
    val context = LocalContext.current
    val inlinePreview = LocalAndroidAttachmentPreview.current
    val imageLoader = LocalNolaImageLoader.current
    val canOpen = canPreviewAttachmentUri(artifact.uri)
    val openInInspectorOrExternal = {
        when (resolveAttachmentPreviewTarget(artifact.uri, hasInlineInspector = inlinePreview != null)) {
            AttachmentPreviewTarget.InlineInspector -> inlinePreview?.invoke(AndroidInlinePreviewRequest(artifact.uri, artifact.mimeType, artifact.name))
            AttachmentPreviewTarget.ExternalBrowser -> openAttachmentPreview(context, artifact.uri, artifact.mimeType, artifact.name)
            AttachmentPreviewTarget.Unsupported -> Unit
        }
    }
    var previewBytes by remember(artifact.uri, imageLoader) { mutableStateOf<ByteArray?>(null) }
    var previewBitmap by remember(artifact.uri, imageLoader) { mutableStateOf<Bitmap?>(null) }
    var showLightbox by remember(artifact.uri) { mutableStateOf(false) }
    if (canOpen && isImageArtifact(artifact)) {
        LaunchedEffect(artifact.uri, imageLoader) {
            val bytes = loadArtifactImageBytes(context, artifact.uri, imageLoader, artifact.name)
            previewBytes = bytes
            previewBitmap = bytes?.let { withContext(Dispatchers.IO) { decodeDownsampledBitmap(it) } }
        }
    }
    if (showLightbox) previewBitmap?.let {
        NolaFullscreenImageLightbox(it, previewBytes, artifact.name, artifact.mimeType) { showLightbox = false }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        previewBitmap?.let { bitmap ->
            Image(
                bitmap.asImageBitmap(), artifact.name,
                Modifier.fillMaxWidth().heightIn(max = 220.dp).clip(RoundedCornerShape(8.dp)).clickable(role = Role.Button) { showLightbox = true },
                contentScale = ContentScale.Fit,
            )
        }
        val titleModifier = if (canOpen) Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) {
            if (previewBitmap != null) showLightbox = true else openInInspectorOrExternal()
        } else Modifier
        Text(artifact.name, titleModifier, style = MaterialTheme.typography.labelMedium,
            color = if (canOpen) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
        listOfNotNull(artifact.mimeType, artifact.operation).filter { it.isNotBlank() }.joinToString(" · ")
            .takeIf { it.isNotEmpty() }?.let { Text(it, style = MaterialTheme.typography.labelSmall) }
    }
}

@Composable
private fun PartCard(content: @Composable () -> Unit) {
    Column(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f), RoundedCornerShape(12.dp))
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f), RoundedCornerShape(12.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) { content() }
}

@Composable
private fun Fact(partId: String, field: CanonicalPartReadField, onReadText: (CanonicalPartTextSnapshot) -> Unit, label: String, value: String, code: Boolean = false) {
    Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (value.length > 2000) TextButton(onClick = { onReadText(CanonicalPartTextSnapshot(partId, field, label, value, code)) }) {
        Text(stringResource(R.string.canonical_reader_open))
    }
    SelectionContainer {
        Text(if (value.length > 2000) value.take(2000) + "…" else value,
            style = MaterialTheme.typography.bodySmall, fontFamily = if (code) FontFamily.Monospace else null)
    }
}

private fun tailForLiveThinking(raw: String, maxChars: Int = 1400, maxLines: Int = 10): String {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return ""
    val suffix = if (trimmed.length > maxChars) trimmed.takeLast(maxChars) else trimmed
    val lines = suffix.split('\n')
    return when {
        lines.size > maxLines -> "…\n" + lines.takeLast(maxLines).joinToString("\n")
        trimmed.length > maxChars -> "…$suffix"
        else -> suffix
    }
}

private fun cleanLiveThinkingPreview(raw: String): String = raw
    .replace(THINKING_HEADING_REGEX, "").replace(THINKING_BOLD_REGEX, "$1")
    .replace(THINKING_INLINE_CODE_REGEX, "$1").replace(THINKING_MULTI_NEWLINE_REGEX, "\n\n").trim()

private fun extractActiveThinkingHeading(reasoning: String?): String? {
    if (reasoning.isNullOrBlank()) return null
    // Bound heading scan to the tail so 5+ minute reasoning streams stay O(1) on the main thread.
    val tail = if (reasoning.length > 2048) reasoning.takeLast(2048) else reasoning
    val lines = tail.lineSequence().toList()
    for (i in lines.lastIndex downTo 0) {
        val line = lines[i].trim()
        if (line.isEmpty()) continue
        if (line.startsWith("**")) {
            var stripped = line.removePrefix("**")
            if (stripped.endsWith(":") || stripped.endsWith("：")) stripped = stripped.dropLast(1)
            if (stripped.endsWith("**")) stripped.removeSuffix("**").trim().takeIf { it.length in 3..60 }?.let { return it }
        }
        if (line.startsWith("#")) line.trimStart('#', ' ').replace("*", "").trim().takeIf { it.length in 3..60 }?.let { return it }
    }
    return null
}
