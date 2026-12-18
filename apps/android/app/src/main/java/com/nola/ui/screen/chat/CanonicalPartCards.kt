package com.nola.ui.screen.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import kotlinx.coroutines.delay
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.widget.Toast
import androidx.core.content.FileProvider
import com.nola.R
import com.nola.core.NolaJson
import com.nola.domain.model.AnswerSource
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.projection.PartArtifact
import com.nola.domain.projection.cardFacts
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDisclosureBar
import com.nola.ui.components.NolaDisclosureChevron
import com.nola.ui.components.ThinkingBody
import com.nola.ui.components.ThinkingBodyVisibleCharactersKey
import com.nola.ui.components.ToolPayloadPanel
import com.nola.ui.components.hostToolDisplayName
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.openableToolUri
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive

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
    // Callers pass a contiguous canonical segment. Keep steps in that order.
    require(parts.all {
        it is ConversationProjectionV1.Part.Reasoning ||
            it is ConversationProjectionV1.Part.Tool ||
            it is ConversationProjectionV1.Part.Compaction
    })
    val activity = parts
    val placeholderId = visibleReasoningPlaceholderId(activity, isLive)
    val visible = activity.filter { it !is ConversationProjectionV1.Part.Reasoning ||
        (thinkingEnabled && (!it.summary.isNullOrBlank() || it.partId == placeholderId)) }
    if (visible.isEmpty()) return
    // The live preview never opens earlier calls, including recovered failures.
    val expanded = choices.expandedFor(activity) ?: false
    val singleReasoning = visible.singleOrNull() as? ConversationProjectionV1.Part.Reasoning
    val hasReasoning = visible.any { it is ConversationProjectionV1.Part.Reasoning }
    val heading = if (isLive) R.string.chat_processing else if (singleReasoning != null) when {
        reasoningIsFinished(singleReasoning.state, isLive) -> R.string.thinking_process
        singleReasoning.summary.isNullOrBlank() -> R.string.chat_processing
        else -> R.string.chat_thinking
    } else if (hasReasoning) {
        R.string.thinking_process
    } else {
        R.string.chat_execution_process
    }
    val steps = visible.filter {
        it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction
    }
    val singleTool = steps.singleOrNull() as? ConversationProjectionV1.Part.Tool
    val completedStageCounts = summarizeCompletedStageCounts(visible)
    val reasoningOnly = visible.all { it is ConversationProjectionV1.Part.Reasoning }
    val activeThinkingSummary = remember(visible, isLive, hasStreamingText) {
        if (!isLive || hasStreamingText) null
        else if (visible.any { it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES }) null
        else visible.asReversed()
            .filterIsInstance<ConversationProjectionV1.Part.Reasoning>()
            .firstOrNull { !it.summary.isNullOrBlank() }
            ?.summary?.trim()
    }
    val isActivelyThinking = activeThinkingSummary != null
    var thinkingStartMs by remember { mutableStateOf<Long?>(null) }
    var thinkingElapsedSec by remember { mutableStateOf<Int?>(null) }
    LaunchedEffect(hasStreamingText) {
        if (hasStreamingText && expanded) {
            onChoicesChanged(choices.expanded(activity, false))
        }
    }
    LaunchedEffect(isActivelyThinking) {
        if (isActivelyThinking) {
            val start = thinkingStartMs ?: System.currentTimeMillis().also { thinkingStartMs = it }
            while (true) {
                thinkingElapsedSec = ((System.currentTimeMillis() - start) / 1000L).toInt().coerceAtLeast(0)
                delay(1000L)
            }
        } else if (thinkingStartMs != null) {
            val start = thinkingStartMs!!
            thinkingElapsedSec = ((System.currentTimeMillis() - start + 500L) / 1000L).toInt().coerceAtLeast(1)
            thinkingStartMs = null
        }
    }
    val activeThinkingHeading = remember(activeThinkingSummary) {
        extractActiveThinkingHeading(activeThinkingSummary)
    }
    val collapsedNarrative = if (isActivelyThinking) {
        val secs = thinkingElapsedSec ?: 0
        val base = if (secs >= 1) stringResource(R.string.chat_thinking_live_seconds, secs)
        else stringResource(R.string.chat_thinking)
        if (!activeThinkingHeading.isNullOrBlank()) "$base · $activeThinkingHeading" else base
    } else if (reasoningOnly) {
        val secs = thinkingElapsedSec
        if (secs != null && secs >= 1) stringResource(R.string.chat_thought_for_seconds, secs)
        else stringResource(if (isLive && !hasStreamingText) R.string.chat_thinking else R.string.thinking_process)
    } else if (isLive) {
        val activeTool = visible.lastOrNull {
            it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES
        } as? ConversationProjectionV1.Part.Tool
        val activeToolIntent = activeTool?.let { tool ->
            val desc = ((tool.input as? kotlinx.serialization.json.JsonObject)?.get("description")
                as? kotlinx.serialization.json.JsonPrimitive)?.content?.trim()
                ?.takeIf { it.isNotEmpty() }
            desc ?: tool.title.trim().takeIf {
                it.isNotEmpty() && !it.equals(tool.capabilityId, ignoreCase = true)
            }
        }
        val betweenTools = !hasStreamingText && completedStageCounts.isNotEmpty() && activeTool == null
        activeToolIntent ?: stringResource(if (betweenTools) R.string.chat_thinking
            else resolveLiveExecutionNarrativeResId(visible, isLive, hasStreamingText))
    } else if (singleTool != null) {
        hostToolDisplayName(singleTool.capabilityId)
    } else if (completedStageCounts.isNotEmpty()) {
        val partsSummary = mutableListOf<String>()
        for ((stage, count) in completedStageCounts) {
            partsSummary += stringResource(stage.doneSummaryResId(), count)
        }
        partsSummary.joinToString(" · ")
    } else {
        stringResource(heading)
    }
    val stageGroups = remember(visible) { groupActivityPartsByStage(visible) }
    val cardShape = RoundedCornerShape(12.dp)
    // Keep pure thinking blocks borderless (Claude/Cursor style); keep card surface for tool pipelines.
    val containerModifier = if (reasoningOnly) {
        Modifier.fillMaxWidth().padding(vertical = 2.dp)
    } else {
        Modifier.fillMaxWidth()
            .clip(cardShape)
            .background(MaterialTheme.colorScheme.surfaceContainer, cardShape)
            .border(0.75.dp, NolaColors.hairlineBorder, cardShape)
            .padding(horizontal = 12.dp)
    }
    val shimmerTransition = rememberInfiniteTransition(label = "thinkingShimmer")
    val shimmerAlpha by shimmerTransition.animateFloat(
        initialValue = 0.55f,
        targetValue = 1.0f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1200, easing = LinearEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "thinkingShimmerAlpha",
    )
    Column(containerModifier) {
        // Lock the collapsed header row to a constant single-line height so state transitions never shift reply text vertically.
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(32.dp)
                .clickable(role = Role.Button) { onChoicesChanged(choices.expanded(activity, !expanded)) },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(modifier = Modifier.size(16.dp), contentAlignment = Alignment.Center) {
                if (isLive) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.primary,
                        trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.25f),
                    )
                } else {
                    Icon(
                        imageVector = Icons.Filled.AutoAwesome,
                        contentDescription = null,
                        modifier = Modifier.size(15.dp),
                        tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.85f),
                    )
                }
            }
            Spacer(Modifier.width(8.dp))
            Text(
                text = collapsedNarrative,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.labelLarge.copy(fontFeatureSettings = "tnum"),
                color = if (isActivelyThinking) {
                    MaterialTheme.colorScheme.onSurface.copy(alpha = shimmerAlpha)
                } else if (isLive) {
                    MaterialTheme.colorScheme.onSurface
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!isLive && steps.size > 1) {
                Spacer(Modifier.width(6.dp))
                Text(
                    text = stringResource(R.string.execution_steps_count, steps.size),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier
                        .clip(RoundedCornerShape(999.dp))
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f))
                        .padding(horizontal = 7.dp, vertical = 2.dp),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.width(4.dp))
            NolaDisclosureChevron(expanded, reasoning = hasReasoning)
        }
        AnimatedVisibility(
            visible = isActivelyThinking && !expanded,
            enter = nolaDisclosureEnter(reasoning = true),
            exit = nolaDisclosureExit(reasoning = true),
        ) {
            val previewText = remember(activeThinkingSummary) {
                cleanLiveThinkingPreview(activeThinkingSummary.orEmpty())
            }
            val needsTopMask = previewText.length > 110 || previewText.count { it == '\n' } >= 3
            val topMaskAlpha by animateFloatAsState(
                targetValue = if (needsTopMask) 0f else 1f,
                animationSpec = tween(durationMillis = 200),
                label = "thinkingTopMaskAlpha",
            )
            val previewScroll = rememberScrollState()
            LaunchedEffect(previewText) {
                if (!previewScroll.isScrollInProgress) {
                    previewScroll.scrollTo(previewScroll.maxValue)
                }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(IntrinsicSize.Min)
                    .padding(start = 6.dp, top = 2.dp, bottom = 6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .width(2.dp)
                        .fillMaxHeight()
                        .background(NolaColors.hairlineBorder),
                )
                Spacer(Modifier.width(10.dp))
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(max = 78.dp)
                        .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
                        .drawWithContent {
                            drawContent()
                            if (topMaskAlpha < 0.99f) {
                                drawRect(
                                    brush = Brush.verticalGradient(
                                        0.0f to Color.Black.copy(alpha = topMaskAlpha),
                                        0.30f to Color.Black,
                                        1.0f to Color.Black,
                                    ),
                                    blendMode = BlendMode.DstIn,
                                )
                            }
                        }
                        .verticalScroll(previewScroll),
                ) {
                    Text(
                        text = previewText,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.9f),
                        modifier = Modifier.padding(top = 4.dp, bottom = 2.dp),
                    )
                }
            }
        }
        AnimatedVisibility(
            visible = expanded,
            enter = nolaDisclosureEnter(reasoning = hasReasoning),
            exit = nolaDisclosureExit(reasoning = hasReasoning),
        ) {
            Column(Modifier.padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val showStageHeaders = stageGroups.size > 1 || visible.any {
                    it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction
                }
                stageGroups.forEachIndexed { groupIndex, group ->
                    key("${group.stage.name}:$groupIndex:${group.parts.first().partId}") {
                        if (showStageHeaders) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(top = if (groupIndex == 0) 2.dp else 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    text = stringResource(group.stage.headerLabelResId()),
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    color = MaterialTheme.colorScheme.primary.copy(alpha = 0.88f),
                                )
                                if (group.parts.size > 1) {
                                    Text(
                                        text = "· ${group.parts.size}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                        group.parts.forEach { part ->
                            key(part.partId) {
                                when (part) {
                                    is ConversationProjectionV1.Part.Reasoning -> ThinkingBody(
                                        thinking = part.summary.orEmpty(),
                                        modifier = Modifier.testTag("assistant.reasoning.block").semantics {
                                            this[ThinkingBodyVisibleCharactersKey] = part.summary.orEmpty().length
                                        },
                                        finished = reasoningIsFinished(part.state, isLive),
                                    )
                                    is ConversationProjectionV1.Part.Compaction -> CanonicalCompactionPillRow(
                                        label = part.summary.takeIf { it.isNotBlank() }
                                            ?: stringResource(R.string.execution_stage_compacting_header),
                                        isRunning = false,
                                    )
                                    is ConversationProjectionV1.Part.Tool -> {
                                        if (AndroidExecutionStage.classifyTool(part.capabilityId) == AndroidExecutionStage.COMPACTING) {
                                            val facts = part.cardFacts()
                                            val visualKind = resolveToolStatusVisualKind(facts.state)
                                            CanonicalCompactionPillRow(
                                                label = facts.summary?.takeIf { it.isNotBlank() }
                                                    ?: stringResource(
                                                        if (visualKind == ToolStatusVisualKind.Running) {
                                                            R.string.execution_stage_compacting_live
                                                        } else {
                                                            R.string.execution_stage_compacting_header
                                                        }
                                                    ),
                                                isRunning = visualKind == ToolStatusVisualKind.Running,
                                            )
                                        } else {
                                            CanonicalActivityRow(
                                                part,
                                                details = part.partId in choices.detailsPartIds,
                                                onDetailsChanged = { onChoicesChanged(choices.details(activity, part.partId, it)) },
                                                onReadText = onReadText,
                                            )
                                        }
                                    }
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
private fun CanonicalCompactionPillRow(
    label: String,
    isRunning: Boolean,
) {
    val pillShape = RoundedCornerShape(999.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(pillShape)
            .background(MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.28f), pillShape)
            .border(0.5.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.22f), pillShape)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (isRunning) {
            CircularProgressIndicator(
                modifier = Modifier.size(13.dp),
                strokeWidth = 1.75.dp,
                color = MaterialTheme.colorScheme.primary,
                trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.25f),
            )
        } else {
            Icon(
                imageVector = Icons.Filled.CheckCircle,
                contentDescription = null,
                modifier = Modifier.size(14.dp),
                tint = NolaColors.success,
            )
        }
        Text(
            text = label,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private val prettyToolJson = NolaJson.Pretty

internal fun formatToolJsonPayload(element: JsonElement): String = when (element) {
    is JsonNull -> ""
    is JsonPrimitive -> if (element.isString) element.content else element.toString()
    else -> runCatching {
        prettyToolJson.encodeToString(JsonElement.serializer(), element)
    }.getOrElse { element.toString() }
}

internal fun formatCanonicalErrorMessage(code: String, displayKey: String?, fallback: String): String {
    fun humanize(raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return ""
        if (trimmed.any { it.isWhitespace() }) return trimmed
        val leaf = trimmed.substringAfterLast('.')
        val spaced = leaf.replace('_', ' ').replace('-', ' ').trim()
        return spaced.replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }
    }
    val primary = displayKey?.let(::humanize).orEmpty().ifBlank { humanize(code) }
    return primary.ifBlank { fallback }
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
    } else {
        formatCanonicalErrorMessage(part.code, part.displayKey, stringResource(R.string.canonical_part_error))
    }
    Column(Modifier.fillMaxWidth().testTag("chat.error.${part.partId}"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(headline, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
        NolaDisclosureBar(
            title = stringResource(if (details) R.string.canonical_hide_details else R.string.canonical_details),
            expanded = details,
            onToggle = { details = !details }
        )
        if (details) {
            Fact(part.partId, CanonicalPartReadField.ErrorIdentity, onReadText, stringResource(R.string.canonical_identity), part.partId)
            val summaryText = listOfNotNull(
                part.code.takeIf { it.isNotBlank() },
                part.displayKey?.takeIf { it.isNotBlank() },
            ).joinToString(" · ")
            if (summaryText.isNotEmpty()) {
                Fact(part.partId, CanonicalPartReadField.ErrorMetadata, onReadText, stringResource(R.string.canonical_preview), summaryText)
            }
        }
    }
}

@Composable
private fun CanonicalActivityRow(part: ConversationProjectionV1.Part.Tool, details: Boolean, onDetailsChanged: (Boolean) -> Unit, onReadText: (CanonicalPartTextSnapshot) -> Unit) {
    val facts = part.cardFacts()
    val visualKind = resolveToolStatusVisualKind(facts.state)
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) { onDetailsChanged(!details) }, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            ToolStatusVisualIcon(visualKind, size = 16.dp, spinnerSize = 16.dp, includeNeutral = true)
            Text(hostToolDisplayName(facts.capabilityId, facts.title), Modifier.weight(1f), style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
            ActivityStateBadge(facts.state)
            NolaDisclosureChevron(details, Modifier.size(18.dp), reasoning = true)
        }
        facts.summary?.takeIf { it.isNotBlank() }?.let { summary ->
            Text(summary, Modifier.padding(start = 24.dp), style = MaterialTheme.typography.bodySmall,
                maxLines = if (details) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
                color = if (visualKind == ToolStatusVisualKind.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (facts.artifacts.isNotEmpty()) {
            Column(Modifier.padding(start = 24.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                facts.artifacts.forEach { ArtifactCard(it) }
            }
        }
        AnimatedVisibility(visible = details, modifier = Modifier.padding(start = 24.dp),
            enter = nolaDisclosureEnter(reasoning = true), exit = nolaDisclosureExit(reasoning = true)) {
            var showRawDetails by remember(part.partId) { mutableStateOf(false) }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val result = facts.result?.let { formatToolJsonPayload(it) }.orEmpty()
                val output = result.ifBlank { facts.preview.orEmpty() }
                ToolPayloadPanel(output, formatToolJsonPayload(facts.input), visualKind == ToolStatusVisualKind.Failed) { input, label, text ->
                    val field = when {
                        input -> CanonicalPartReadField.ToolInput
                        result.isBlank() -> CanonicalPartReadField.ToolPreview
                        else -> CanonicalPartReadField.ToolResult
                    }
                    onReadText(CanonicalPartTextSnapshot(part.partId, field, label, text, true))
                }
                val friendlyOrigin = listOfNotNull(facts.origin.providerTitle, facts.origin.namespace).joinToString(" · ")
                if (friendlyOrigin.isNotEmpty()) {
                    Text(friendlyOrigin, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                facts.permission?.let { permission ->
                    Fact(part.partId, CanonicalPartReadField.ToolPermission, onReadText, stringResource(R.string.canonical_permission_record), listOfNotNull(permission.rationale, permission.permissionDomain, permission.decision).joinToString(" · "))
                }
                facts.preview?.takeIf { it != output }?.let {
                    Fact(part.partId, CanonicalPartReadField.ToolPreview, onReadText, stringResource(R.string.canonical_preview), it, code = true)
                }
                facts.startedAtMs?.let {
                    Fact(part.partId, CanonicalPartReadField.ToolStarted, onReadText, stringResource(R.string.canonical_started), formatTimestamp(it))
                }
                facts.finishedAtMs?.let {
                    Fact(part.partId, CanonicalPartReadField.ToolFinished, onReadText, stringResource(R.string.canonical_finished), formatTimestamp(it))
                }
                NolaDisclosureBar(
                    title = stringResource(R.string.canonical_raw_details),
                    expanded = showRawDetails,
                    onToggle = { showRawDetails = !showRawDetails },
                )
                AnimatedVisibility(visible = showRawDetails, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(listOfNotNull(facts.capabilityId, facts.origin.providerTitle, facts.origin.namespace).joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Fact(part.partId, CanonicalPartReadField.ToolOrigin, onReadText, stringResource(R.string.canonical_origin), listOfNotNull(facts.origin.kind, facts.origin.providerId, facts.origin.providerTitle, facts.origin.namespace).joinToString(" · "))
                        facts.permission?.let { Fact(part.partId, CanonicalPartReadField.ToolPermissionIdentity, onReadText, stringResource(R.string.canonical_permission_record), it.requestId) }
                        // Owner facts are selectable display only; there is intentionally no open/download action.
                        facts.fullOutput?.let { owner -> Fact(part.partId, CanonicalPartReadField.ToolOutputOwner, onReadText, stringResource(R.string.canonical_retained_output),
                            listOf(owner.messageId, owner.partId, owner.toolCallId).joinToString(" · ")) }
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
                    index = index,
                    title = facts.title,
                    uri = facts.uri,
                    onClick = {
                        openAnswerSource(context, AnswerSource(id = facts.identity, sourceId = facts.sourceId, title = facts.title, uri = facts.uri, mimeType = facts.mimeType))
                    },
                    trailing = {
                        IconButton(onClick = { details = true }, modifier = Modifier.size(38.dp)) {
                            Icon(Icons.Filled.Info, stringResource(R.string.canonical_details), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                        }
                    },
                )
                if (details) NolaAlertDialog(onDismissRequest = { details = false }, title = { Text(facts.title) },
                    text = { SelectionContainer { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(facts.uri, style = MaterialTheme.typography.bodySmall)
                        facts.location?.let { Text(listOfNotNull(it.section, it.page?.let { "p. $it" }, it.lineStart?.let { start -> "L$start–${it.lineEnd ?: start}" }).joinToString(" · ")) }
                        facts.snippet?.let { Text(it) }
                        facts.evidence?.usage?.let { Text(listOfNotNull(it.title, it.source, it.observedAt).joinToString(" · ")) }
                    } } },
                    confirmButton = { TextButton(onClick = { details = false }) { Text(stringResource(R.string.common_done)) } })
            }
        }
        if (references.size > 3) TextButton(onClick = { expanded = !expanded }, modifier = Modifier.testTag("chat.sources.toggle")) {
            Text(stringResource(if (expanded) R.string.chat_sources_fewer else R.string.chat_sources_all), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        parts.filterIsInstance<ConversationProjectionV1.Part.Attachment>().forEach { part ->
            key(part.partId) { PartCard { ArtifactCard(PartArtifact(part.uri, part.name, part.mimeType, part.operation)) } }
        }
    }
}

internal enum class ToolStatusVisualKind {
    Running,
    Completed,
    Failed,
    Waiting,
    Neutral,
}

internal fun resolveToolStatusVisualKind(state: ConversationProjectionV1.ActivityState): ToolStatusVisualKind = when (state) {
    ConversationProjectionV1.ActivityState.Running,
    ConversationProjectionV1.ActivityState.Pending -> ToolStatusVisualKind.Running
    ConversationProjectionV1.ActivityState.Completed -> ToolStatusVisualKind.Completed
    ConversationProjectionV1.ActivityState.Failed -> ToolStatusVisualKind.Failed
    ConversationProjectionV1.ActivityState.WaitingForPermission,
    ConversationProjectionV1.ActivityState.WaitingForInput -> ToolStatusVisualKind.Waiting
    ConversationProjectionV1.ActivityState.Sealed,
    ConversationProjectionV1.ActivityState.Cancelled -> ToolStatusVisualKind.Neutral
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
private fun ToolStatusVisualIcon(
    visualKind: ToolStatusVisualKind,
    size: Dp,
    spinnerSize: Dp = size,
    includeNeutral: Boolean = false,
) {
    val color = visualKind.tintColor()
    val icon = when (visualKind) {
        ToolStatusVisualKind.Running -> {
            CircularProgressIndicator(
                modifier = Modifier.size(spinnerSize),
                strokeWidth = 2.dp,
                color = color,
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
        modifier = Modifier
            .widthIn(max = 180.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(color.copy(alpha = 0.14f))
            .padding(horizontal = 7.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        ToolStatusVisualIcon(visualKind, size = 12.dp, spinnerSize = 11.dp)
        Text(
            label,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            color = color,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

internal data class AndroidInlinePreviewRequest(
    val uri: String,
    val mimeType: String?,
    val title: String,
)

internal val LocalAndroidAttachmentPreview =
    androidx.compose.runtime.staticCompositionLocalOf<((AndroidInlinePreviewRequest) -> Unit)?> { null }

internal fun canPreviewAttachmentUri(uriString: String): Boolean {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return false
    return isExternalAnswerSource(trimmed) ||
        trimmed.startsWith("content://", ignoreCase = true) ||
        trimmed.startsWith("file:", ignoreCase = true) ||
        trimmed.startsWith("/")
}

internal fun openAttachmentPreview(
    context: Context,
    uriString: String,
    mimeType: String?,
    title: String,
) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return
    if (isExternalAnswerSource(trimmed)) {
        openAnswerSource(context, AnswerSource(id = trimmed, sourceId = trimmed, title = title, uri = trimmed, mimeType = mimeType))
        return
    }
    runCatching {
        val targetUri: Uri = when {
            trimmed.startsWith("content://", ignoreCase = true) -> Uri.parse(trimmed)
            trimmed.startsWith("file:", ignoreCase = true) || trimmed.startsWith("/") -> {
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
        val message = runCatching {
            context.getString(R.string.chat_attachment_open_failed)
        }.getOrNull()?.takeIf { it.isNotBlank() }
            ?: error.localizedMessage?.takeIf { it.isNotBlank() }
            ?: error.javaClass.simpleName
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
    }
}

internal enum class AttachmentPreviewTarget {
    InlineInspector,
    ExternalBrowser,
    Unsupported,
}

internal fun resolveAttachmentPreviewTarget(
    uriString: String,
    hasInlineInspector: Boolean = true,
): AttachmentPreviewTarget {
    val trimmed = uriString.trim()
    if (!canPreviewAttachmentUri(trimmed)) return AttachmentPreviewTarget.Unsupported
    if (isExternalAnswerSource(trimmed)) return AttachmentPreviewTarget.ExternalBrowser
    return if (hasInlineInspector) AttachmentPreviewTarget.InlineInspector else AttachmentPreviewTarget.ExternalBrowser
}

private const val ARTIFACT_IMAGE_MAX_BYTES = 5 * 1024 * 1024
internal const val ARTIFACT_TEXT_PREVIEW_MAX_BYTES = 128 * 1024
internal const val ARTIFACT_TEXT_TRUNCATION_NOTICE = "\n\n… [truncated at 128 KB]"

internal fun isImagePreviewUri(uriString: String, mimeType: String?): Boolean {
    val mime = mimeType?.trim()?.lowercase(java.util.Locale.ROOT).orEmpty()
    if (mime.startsWith("image/")) return true
    val lowerUri = uriString.trim().lowercase(java.util.Locale.ROOT)
        .substringBefore('?')
        .substringBefore('#')
    return lowerUri.endsWith(".png") || lowerUri.endsWith(".jpg") || lowerUri.endsWith(".jpeg") ||
        lowerUri.endsWith(".webp") || lowerUri.endsWith(".gif") || lowerUri.endsWith(".bmp") ||
        lowerUri.endsWith(".heic") || lowerUri.endsWith(".heif")
}

internal fun isImageArtifact(artifact: PartArtifact): Boolean =
    isImagePreviewUri(artifact.uri, artifact.mimeType)

private fun localFilePathFromUri(uriString: String): String? {
    val trimmed = uriString.trim()
    if (trimmed.startsWith("/")) return trimmed
    if (!trimmed.startsWith("file:", ignoreCase = true)) return null
    return runCatching { java.net.URI(trimmed).path }.getOrNull()
        ?.takeIf { it.isNotBlank() }
        ?: runCatching { Uri.parse(trimmed).path }.getOrNull()?.takeIf { it.isNotBlank() }
        ?: trimmed.removePrefix("file://").removePrefix("file:").substringBefore('?').substringBefore('#').takeIf { it.isNotBlank() }
}

private fun <T> withLocalAttachmentStream(
    context: Context?,
    trimmed: String,
    maxFileBytes: Long? = null,
    read: (InputStream) -> T,
): T? = when {
    trimmed.startsWith("content://", ignoreCase = true) ->
        context?.contentResolver?.openInputStream(Uri.parse(trimmed))?.use(read)
    trimmed.startsWith("file:", ignoreCase = true) || trimmed.startsWith("/") -> {
        val file = localFilePathFromUri(trimmed)?.let(::File)
        if (file == null || !file.isFile || (maxFileBytes != null && file.length() > maxFileBytes)) null
        else file.inputStream().use(read)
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

internal suspend fun loadArtifactImageBitmap(context: Context, uriString: String): Bitmap? = withContext(Dispatchers.IO) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty()) return@withContext null
    runCatching {
        val bytes = openableToolUri(trimmed)?.let { safeUrl ->
            val connection = (URL(safeUrl).openConnection() as? HttpURLConnection) ?: return@runCatching null
            connection.connectTimeout = 5_000
            connection.readTimeout = 10_000
            connection.instanceFollowRedirects = false
            try {
                if (connection.responseCode !in 200..299) return@runCatching null
                val contentType = connection.contentType?.lowercase(Locale.ROOT).orEmpty()
                if (contentType.isNotBlank() && !contentType.startsWith("image/")) return@runCatching null
                readBoundedStream(connection.inputStream, ARTIFACT_IMAGE_MAX_BYTES, failOnOverflow = true)?.first
            } finally {
                connection.disconnect()
            }
        } ?: withLocalAttachmentStream(context, trimmed, ARTIFACT_IMAGE_MAX_BYTES.toLong()) {
            readBoundedStream(it, ARTIFACT_IMAGE_MAX_BYTES, failOnOverflow = true)?.first
        } ?: return@runCatching null
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
    }.getOrNull()
}

private val PNG_MAGIC = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
private val PDF_MAGIC = "%PDF-".encodeToByteArray()

private fun looksLikeBinaryPayload(bytes: ByteArray): Boolean {
    if (bytes.isEmpty()) return false
    if (bytes.size >= PNG_MAGIC.size && PNG_MAGIC.indices.all { bytes[it] == PNG_MAGIC[it] }) return true
    if (bytes.size >= PDF_MAGIC.size && PDF_MAGIC.indices.all { bytes[it] == PDF_MAGIC[it] }) return true
    return (0 until minOf(bytes.size, 8 * 1024)).any { bytes[it] == 0.toByte() }
}

private fun trimTrailingIncompleteUtf8Sequence(bytes: ByteArray): ByteArray {
    if (bytes.isEmpty()) return bytes
    var end = bytes.size
    var continuationCount = 0
    while (end > 0 && continuationCount < 4) {
        val b = bytes[end - 1].toInt() and 0xFF
        if ((b and 0xC0) == 0x80) {
            continuationCount++
            end--
            continue
        }
        val expectedLength = when {
            (b and 0x80) == 0 -> 1
            (b and 0xE0) == 0xC0 -> 2
            (b and 0xF0) == 0xE0 -> 3
            (b and 0xF8) == 0xF0 -> 4
            else -> return bytes.copyOf(end - 1)
        }
        return if (continuationCount + 1 < expectedLength) bytes.copyOf(end - 1) else bytes
    }
    return bytes.copyOf(end)
}

internal suspend fun loadAttachmentPreviewText(
    context: Context?,
    uriString: String,
    mimeType: String?,
): String? = withContext(Dispatchers.IO) {
    val trimmed = uriString.trim()
    if (trimmed.isEmpty() || isImagePreviewUri(trimmed, mimeType)) return@withContext null
    val mime = mimeType?.trim()?.lowercase(Locale.ROOT).orEmpty()
    val lowerUri = trimmed.lowercase(Locale.ROOT).substringBefore('?').substringBefore('#')
    val looksText = mime.startsWith("text/") ||
        mime.contains("json") || mime.contains("xml") || mime.contains("yaml") || mime.contains("javascript") ||
        listOf(".txt", ".md", ".markdown", ".json", ".yaml", ".yml", ".toml", ".xml", ".csv", ".log",
            ".rs", ".kt", ".kts", ".java", ".swift", ".ts", ".tsx", ".js", ".jsx", ".py", ".sh", ".sql", ".html", ".css")
            .any { lowerUri.endsWith(it) }
    if (!looksText) return@withContext null
    runCatching {
        val (rawBytes, truncated) = withLocalAttachmentStream(context, trimmed) {
            readBoundedStream(it, ARTIFACT_TEXT_PREVIEW_MAX_BYTES, failOnOverflow = false)
        } ?: return@runCatching null
        if (looksLikeBinaryPayload(rawBytes)) return@runCatching null
        val decoded = (if (truncated) trimTrailingIncompleteUtf8Sequence(rawBytes) else rawBytes).toString(Charsets.UTF_8)
        if (truncated) decoded + (context?.getString(R.string.chat_artifact_text_truncated) ?: ARTIFACT_TEXT_TRUNCATION_NOTICE)
        else decoded
    }.getOrNull()
}

@Composable
private fun ArtifactCard(artifact: PartArtifact) {
    val context = LocalContext.current
    val inlinePreview = LocalAndroidAttachmentPreview.current
    val canOpen = canPreviewAttachmentUri(artifact.uri)
    val openInInspectorOrExternal = {
        val req = AndroidInlinePreviewRequest(artifact.uri, artifact.mimeType, artifact.name)
        when (resolveAttachmentPreviewTarget(artifact.uri, hasInlineInspector = inlinePreview != null)) {
            AttachmentPreviewTarget.InlineInspector -> inlinePreview?.invoke(req)
            AttachmentPreviewTarget.ExternalBrowser -> openAttachmentPreview(context, artifact.uri, artifact.mimeType, artifact.name)
            AttachmentPreviewTarget.Unsupported -> Unit
        }
    }
    val showImagePreview = canOpen && isImageArtifact(artifact)
    var previewBitmap by remember(artifact.uri) { mutableStateOf<Bitmap?>(null) }
    if (showImagePreview) {
        LaunchedEffect(artifact.uri) {
            previewBitmap = loadArtifactImageBitmap(context, artifact.uri)
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        previewBitmap?.let { bitmap ->
            Image(
                bitmap = bitmap.asImageBitmap(),
                contentDescription = artifact.name,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 220.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button) {
                        openInInspectorOrExternal()
                    },
                contentScale = ContentScale.Fit,
            )
        }
        val titleModifier = if (canOpen) Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) {
            openInInspectorOrExternal()
        } else Modifier
        Text(artifact.name, titleModifier, style = MaterialTheme.typography.labelMedium,
            color = if (canOpen) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
        val metadata = listOfNotNull(artifact.mimeType, artifact.operation).filter { it.isNotBlank() }.joinToString(" · ")
        if (metadata.isNotEmpty()) Text(metadata, style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
private fun PartCard(content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f), RoundedCornerShape(12.dp))
        .border(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f), RoundedCornerShape(12.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)) { content() }
}

@Composable
private fun Fact(partId: String, field: CanonicalPartReadField, onReadText: (CanonicalPartTextSnapshot) -> Unit,
    label: String, value: String, code: Boolean = false) {
    Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (value.length > 2000) {
        TextButton(onClick = { onReadText(CanonicalPartTextSnapshot(partId, field, label, value, code)) }) {
            Text(stringResource(R.string.canonical_reader_open))
        }
    }
    SelectionContainer {
        Text(if (value.length > 2000) value.take(2000) + "…" else value,
            style = MaterialTheme.typography.bodySmall, fontFamily = if (code) FontFamily.Monospace else null)
    }
}

private fun cleanLiveThinkingPreview(raw: String): String {
    return raw
        .replace(Regex("(?m)^\\s*#{1,6}\\s+"), "")
        .replace(Regex("\\*\\*(.+?)\\*\\*"), "$1")
        .replace(Regex("`([^`]+)`"), "$1")
        .replace(Regex("\\n{3,}"), "\n\n")
        .trim()
}

private fun extractActiveThinkingHeading(reasoning: String?): String? {
    if (reasoning.isNullOrBlank()) return null
    val lines = reasoning.lineSequence().toList()
    for (i in lines.lastIndex downTo 0) {
        val line = lines[i].trim()
        if (line.isEmpty()) continue
        if (line.startsWith("**")) {
            var stripped = line.removePrefix("**")
            if (stripped.endsWith(":") || stripped.endsWith("：")) stripped = stripped.dropLast(1)
            if (stripped.endsWith("**")) {
                val heading = stripped.removeSuffix("**").trim()
                if (heading.length in 3..60) return heading
            }
        }
        if (line.startsWith("#")) {
            val heading = line.trimStart('#', ' ').replace("*", "").trim()
            if (heading.length in 3..60) return heading
        }
    }
    return null
}
