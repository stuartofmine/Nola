package com.nola.ui.screen.chat

import android.content.*
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.*
import android.provider.MediaStore
import android.util.Base64
import android.widget.MediaController
import android.widget.Toast
import android.widget.VideoView
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.LayoutDirection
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
import com.nola.data.local.CorePresentationPolicy
import com.nola.data.local.CorePresentationPolicy.ReplyActivity
import com.nola.domain.model.AnswerSource
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.ReplyProgress
import com.nola.domain.projection.*
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.io.*
import java.text.DateFormat
import java.util.*
import kotlinx.coroutines.delay

private val prettyToolJson = NolaJson.Pretty
private val PNG_MAGIC = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
private val PDF_MAGIC = "%PDF-".encodeToByteArray()
private val IMAGE_FILENAME_SANITIZE_REGEX = Regex("[^A-Za-z0-9._-]")
private val IMAGE_EXTENSIONS = listOf(".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".heic", ".heif")
private val VIDEO_EXTENSIONS = listOf(".mp4", ".m4v", ".mov", ".webm")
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
    answered: Boolean = hasStreamingText,
    interaction: ConversationProjectionV1.ActivityState? = null,
    hostEvents: List<HostAgentToolEvent> = emptyList(),
    fallbackThinking: String = "",
    replyProgress: ReplyProgress? = null,
    hostPreamble: String? = null,
    thinkingFinished: Boolean = false,
    modelRetry: String? = null,
    compacting: Boolean = false,
    allowWaiting: Boolean = true,
    modifier: Modifier = Modifier,
) {
    val visible = remember(parts, thinkingEnabled) {
        parts.filter { it !is ConversationProjectionV1.Part.Reasoning || thinkingEnabled && !it.summary.isNullOrBlank() }
    }
    val tools = remember(visible) {
        visible.filterIsInstance<ConversationProjectionV1.Part.Tool>().filterNot { it.isCompactionStatus() }
    }
    val calls = remember(hostEvents) { hostEvents.filterNot { it.isCompactionStatus() } }
    val compactingNow = isLive && (compacting || visible.any {
        it is ConversationProjectionV1.Part.Tool && it.state == ConversationProjectionV1.ActivityState.Running && it.isCompactionStatus()
    } || hostEvents.any { it.hasUnfinishedStatus() && it.isCompactionStatus() })
    val reasoning = if (thinkingEnabled) {
        parts.lastOrNull { it is ConversationProjectionV1.Part.Reasoning } as? ConversationProjectionV1.Part.Reasoning
    } else null
    // Only Core's public summary is displayable. A previous step or a
    // synthetic title must never be opened in place of a fresh summary.
    val fallback = fallbackThinking.takeIf { thinkingEnabled && reasoning == null && it.isNotBlank() }
    val latestSummary = remember(reasoning, replyProgress, fallback) {
        when {
            reasoning != null -> reasoning.summary?.takeIf { it.isNotBlank() }
            replyProgress != null -> replyProgress.activeReasoning(fallback.orEmpty())
            else -> fallback
        }
    }
    val hasReasoning = fallback != null || visible.any { it is ConversationProjectionV1.Part.Reasoning }
    val thinking = thinkingEnabled && when {
        reasoning != null -> parts.lastOrNull() === reasoning && !reasoningIsFinished(reasoning.state, isLive)
        replyProgress != null -> replyProgress.activeReasoningStartUtf16 != null
        else -> !thinkingFinished && fallback != null
    }
    val tool = when {
        tools.isNotEmpty() -> canonicalToolLabel(tools, interaction, isLive)
        calls.isNotEmpty() -> hostToolLabel(calls, interaction, isLive)
        else -> null
    }
    val single = tools.singleOrNull()
    val singleId = single?.let { it.toolCallId.ifBlank { it.partId } } ?: calls.singleOrNull()?.id
    val canExpand = tool != null || hasReasoning || hostPreamble != null
    // Beside plain words the header says it: a line above them would push them down.
    val retry = modelRetry.takeIf { canExpand || !hasStreamingText }
    // Feed the same Core facts for a journal projection and a Host stream.
    // The shared policy owns phase priority, including when prose takes over.
    val phase = CorePresentationPolicy.replyActivity(
        live = isLive,
        input = interaction != null || tool?.attention == true,
        executing = compactingNow || retry != null || tool?.active == true,
        answer = hasStreamingText && !(reasoning == null && thinking),
        thinking = thinking,
        history = canExpand || !allowWaiting || visible.isNotEmpty() || hostEvents.isNotEmpty(),
    )
    val expanded = CorePresentationPolicy.replyDetailsOpen(
        live = isLive, answered = answered,
        reasoning = fallback != null || visible.any { it is ConversationProjectionV1.Part.Reasoning && !it.summary.isNullOrBlank() },
        calls = if (tools.isNotEmpty()) tools.size else calls.size, choice = choices.choice)
    // Words that lead straight to the next tool do not replace the title.
    var fromStep by remember { mutableStateOf(false) }
    if (isLive) LaunchedEffect(phase) {
        if (phase == ReplyActivity.Answer) { delay(NolaReplyMotion.delayMs.toLong()); fromStep = false }
        else fromStep = phase == ReplyActivity.Thinking || phase == ReplyActivity.Executing
    }
    val label = if (isLive && fromStep && phase == ReplyActivity.Answer) reasoningReplyLabel(finished = false) else when (phase) {
        ReplyActivity.Waiting -> if (allowWaiting) pendingReplyLabel() else return
        ReplyActivity.Thinking -> reasoningReplyLabel(finished = false)
        ReplyActivity.Input -> tool?.takeIf { it.attention } ?: ReplyActivityLabel(stringResource(
            if (interaction == ConversationProjectionV1.ActivityState.WaitingForInput) R.string.canonical_waiting_input
            else R.string.canonical_waiting_permission), attention = true)
        ReplyActivity.Executing -> when {
            compactingNow -> ReplyActivityLabel(stringResource(R.string.chat_context_compacting), active = true)
            retry != null -> ReplyActivityLabel(retry, active = true)
            else -> tool ?: return
        }
        ReplyActivity.Answer, ReplyActivity.Settled -> when {
            tool != null -> if (tool.active) tool.copy(active = false) else tool
            hasReasoning -> reasoningReplyLabel(finished = true)
            // A valid tool boundary can outlive a filtered or omitted tool row.
            hostPreamble != null -> ReplyActivityLabel(stringResource(R.string.chat_tool_activity))
            // A restored history can end with an unsealed automatic compaction.
            // It is not a finished result and may no longer be running.
            visible.isNotEmpty() -> {
                val completed = visible.lastOrNull { it !is ConversationProjectionV1.Part.Tool ||
                    it.state == ConversationProjectionV1.ActivityState.Completed } ?: return
                ReplyActivityLabel(LocalContext.current.canonicalCompactionLabel(completed))
            }
            hostEvents.isNotEmpty() -> {
                val completed = hostEvents.lastOrNull { !it.hasUnfinishedStatus() } ?: return
                ReplyActivityLabel(LocalContext.current.hostCompactionLabel(completed))
            }
            else -> return
        }
    }
    Column(modifier.fillMaxWidth()) {
        val tag = if (tool == null && hostPreamble == null) "chat.reply.activity" else "chat.tool.activity"
        ReplyActivityLine(label, Modifier.testTag(tag), expanded, if (!canExpand) null else {
            { onChoicesChanged(choices.toggle(expanded, singleId)) }
        })
        if (!canExpand) return@Column
        AnimatedVisibility(expanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            // Keep the live preview in place during its exit. Switching to
            // the full history here would flash earlier tools as prose starts.
            val preview = remember { choices.choice == null } && choices.choice != true
            Column(Modifier.padding(start = 10.dp, top = 4.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) details@{
                if (preview) {
                    // A tool that starts as the panel closes would push the thoughts out of it.
                    var openTools by remember { mutableStateOf(tools) }
                    var openCalls by remember { mutableStateOf(calls) }
                    if (expanded) SideEffect { openTools = tools; openCalls = calls }
                    val toolRows = if (expanded) tools else openTools
                    val callRows = if (expanded) calls else openCalls
                    // Compact live tool status rows so parallel & sequential tools remain
                    // clearly visible without yo-yo collapsing between thinking and tools.
                    if (toolRows.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            toolRows.takeLast(6).forEach { part ->
                                val title = part.activityLabel()
                                val target = part.affectedResources.firstOrNull()?.uri?.substringAfterLast('/')
                                CompactLiveToolRow(
                                    title = title,
                                    target = target?.takeUnless { title.contains(it, ignoreCase = true) },
                                    running = part.state == ConversationProjectionV1.ActivityState.Running ||
                                        part.state == ConversationProjectionV1.ActivityState.Pending,
                                    failed = part.state == ConversationProjectionV1.ActivityState.Failed,
                                    cancelled = part.state == ConversationProjectionV1.ActivityState.Cancelled,
                                )
                            }
                        }
                    } else if (callRows.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            callRows.takeLast(6).forEach { event ->
                                val title = hostToolDisplayName(event.toolName)
                                val target = event.argsPreview.takeIf { it.isNotBlank() && !it.startsWith('{') && !title.contains(it, ignoreCase = true) }
                                val normalizedStatus = event.status.lowercase()
                                CompactLiveToolRow(
                                    title = title,
                                    target = target,
                                    running = normalizedStatus == "running" || normalizedStatus == "pending" || normalizedStatus == "waiting",
                                    failed = event.error || normalizedStatus == "failed" || normalizedStatus == "error",
                                    cancelled = normalizedStatus == "cancelled",
                                )
                            }
                        }
                    }
                    // The latest thoughts stay while the tool they led to runs and
                    // while the panel closes. Keep their offset, not their text.
                    var last by remember { mutableStateOf(replyProgress) }
                    if (replyProgress?.activeReasoningStartUtf16 != null) SideEffect { last = replyProgress }
                    val paragraph = latestSummary ?: last?.activeReasoning(fallback.orEmpty())
                    if (paragraph != null) key(reasoning?.partId) {
                        ReasoningDetail(paragraph, finished = false, preview = true)
                    }
                    return@details
                }
                if (fallback != null) ReasoningDetail(fallback, finished = phase != ReplyActivity.Thinking)
                if (hostPreamble != null) ProgressDetail(hostPreamble)
                if (hostEvents.isNotEmpty()) {
                    HostToolDetails(hostEvents, choices, calls.size == 1, onChoicesChanged)
                }
                visible.forEach { part ->
                    key(part.partId) {
                        when (part) {
                            is ConversationProjectionV1.Part.Text -> ProgressDetail(part.disclosedMarkdown, Modifier.testTag("chat.part.${part.partId}"))
                            is ConversationProjectionV1.Part.Reasoning -> ReasoningDetail(
                                part.summary.orEmpty(),
                                finished = phase != ReplyActivity.Thinking || reasoningIsFinished(part.state, isLive),
                            )
                            is ConversationProjectionV1.Part.Compaction -> ReplyActivityLine(ReplyActivityLabel(LocalContext.current.canonicalCompactionLabel(part)))
                            is ConversationProjectionV1.Part.Tool -> if (part.isCompactionStatus()) {
                                if (part.state == ConversationProjectionV1.ActivityState.Completed) ReplyActivityLine(ReplyActivityLabel(LocalContext.current.canonicalCompactionLabel(part)))
                            } else {
                                val callId = part.toolCallId.ifBlank { part.partId }
                                CanonicalActivityRow(part, single != null || callId in choices.detailsCallIds,
                                    { onChoicesChanged(choices.details(callId, it)) }, onReadText, showHeader = single == null)
                            }
                            else -> Unit
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ProgressDetail(text: String, modifier: Modifier = Modifier) {
    SelectionContainer(modifier.testTag("chat.reply.preamble")) {
        Text(text.trim(), style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun ReasoningDetail(summary: String, finished: Boolean, preview: Boolean = false) {
    val line = NolaColors.hairlineBorder
    ThinkingBody(summary, Modifier.testTag("assistant.reasoning.block")
        .semantics { this[ThinkingBodyVisibleCharactersKey] = summary.length }
        .then(if (preview) Modifier else Modifier.drawBehind {
            val x = if (layoutDirection == LayoutDirection.Ltr) 1.dp.toPx() else size.width - 1.dp.toPx()
            drawLine(line, Offset(x, 0f), Offset(x, size.height), 2.dp.toPx())
        }.padding(start = 12.dp)), finished = finished, preview = preview)
}

// Core journals automatic compaction as a builtin status. It is never a completed user tool.
internal fun ConversationProjectionV1.Part.Tool.isCompactionStatus(): Boolean =
    capabilityId == COMPACTION_STATUS && (origin.kind == "builtin" || origin.kind == "core") &&
        (state == ConversationProjectionV1.ActivityState.Completed || state == ConversationProjectionV1.ActivityState.Running)

internal fun Context.hostCompactionLabel(event: HostAgentToolEvent) =
    compactionLabel(event.args["tokens_before"]?.toString(), event.args["tokens_after"]?.toString(), event.resultSummary)

private fun Context.canonicalCompactionLabel(part: ConversationProjectionV1.Part): String {
    val tool = part as? ConversationProjectionV1.Part.Tool
    val input = tool?.input as? JsonObject
    val fields = (input?.get("value") as? JsonObject) ?: input
    return compactionLabel(
        (fields?.get("tokens_before") as? JsonPrimitive)?.contentOrNull,
        (fields?.get("tokens_after") as? JsonPrimitive)?.contentOrNull,
        tool?.summary ?: (part as? ConversationProjectionV1.Part.Compaction)?.summary,
    )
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

// The live journal mirrors the summary into {summary, is_error} and a preview.
// Keep actual outputs (including arbitrary text from tools) byte-for-byte intact.
private fun CanonicalToolCardFacts.localized(locale: Locale): CanonicalToolCardFacts {
    if (origin.kind != "builtin" && origin.kind != "core") return this
    val raw = summary ?: return this
    val label = BuiltinToolNames.summary(capabilityId, raw, locale)
    if (label == raw) return this
    val mirrored = result is JsonObject && result.keys == setOf("summary", "is_error") &&
        result["summary"] == JsonPrimitive(raw) && (result["is_error"] as? JsonPrimitive)?.booleanOrNull != null
    return copy(
        summary = label,
        result = if (mirrored) JsonPrimitive(label) else result,
        preview = if (preview == raw) label else preview,
    )
}

@Composable
private fun CanonicalActivityRow(
    part: ConversationProjectionV1.Part.Tool,
    details: Boolean,
    onDetailsChanged: (Boolean) -> Unit,
    onReadText: (CanonicalPartTextSnapshot) -> Unit,
    showHeader: Boolean,
) {
    val locale = LocalConfiguration.current.locales[0]
    val facts = remember(part, locale) { part.cardFacts().localized(locale) }
    val preview = remember(part.input, part.capabilityId, part.executionStage) { part.commandPreview() }
    val visualKind = resolveToolStatusVisualKind(facts.state)
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (showHeader) Row(
            Modifier.fillMaxWidth().testTag("chat.tool.call")
                .clickable(role = Role.Button, onClickLabel = stringResource(
                    if (details) R.string.common_collapse else R.string.common_expand)) { onDetailsChanged(!details) }
                .minimumInteractiveComponentSize(),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(if (preview == null) hostToolIcon(facts.capabilityId, part.executionStage) else NolaIcons.Execution,
                contentDescription = null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(preview ?: part.activityLabel(),
                Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
                fontFamily = if (preview != null) FontFamily.Monospace else null,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            ActivityStateBadge(facts.state)
        }
        if (!details && visualKind == ToolStatusVisualKind.Failed) facts.summary
            ?.takeIf { it.isNotBlank() && !com.nola.util.hostToolContainsSensitiveData(it) }?.let { summary ->
                Text(summary, Modifier.padding(start = 24.dp, bottom = 6.dp), style = MaterialTheme.typography.bodySmall,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.error)
            }
        AnimatedVisibility(details, Modifier.padding(start = if (showHeader) 24.dp else 0.dp), nolaDisclosureEnter(reasoning = true), nolaDisclosureExit(reasoning = true)) {
            var showTechnicalDetails by remember(part.partId) { mutableStateOf(false) }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                val result = remember(facts.result) { facts.result?.let(::formatToolJsonPayload).orEmpty() }
                val output = result.ifBlank { facts.preview.orEmpty() }
                val inputText = remember(facts.input) { formatToolJsonPayload(facts.input) }
                val command = remember(part.input) { part.commandText()?.takeUnless { com.nola.util.hostToolContainsSensitiveData(it) } }
                if (command != null) Fact(part.partId, CanonicalPartReadField.ToolInput, onReadText,
                    stringResource(R.string.execution_stage_command_header), command, code = true)
                ToolPayloadPanel(output, inputText, visualKind == ToolStatusVisualKind.Failed) { input, label, text ->
                    val field = when {
                        input -> CanonicalPartReadField.ToolInput
                        result.isBlank() -> CanonicalPartReadField.ToolPreview
                        else -> CanonicalPartReadField.ToolResult
                    }
                    onReadText(CanonicalPartTextSnapshot(part.partId, field, label, text, true))
                }
                val (mediaArtifacts, metadata) = remember(facts.artifacts) {
                    facts.artifacts.partition { isImageArtifact(it) || isVideoArtifact(it) }
                }
                mediaArtifacts.forEach { ArtifactCard(it) }
                if (output.isBlank()) facts.summary?.takeIf { it.isNotBlank() }?.let {
                    Fact(part.partId, CanonicalPartReadField.ToolPreview, onReadText, stringResource(R.string.canonical_preview), it)
                }
                NolaDisclosureBar(
                    title = stringResource(R.string.activity_technical_details),
                    expanded = showTechnicalDetails,
                    onToggle = { showTechnicalDetails = !showTechnicalDetails },
                    modifier = Modifier.testTag("chat.tool.technical"),
                )
                AnimatedVisibility(showTechnicalDetails, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        metadata.forEach { ArtifactCard(it) }
                        facts.startedAtMs?.let { Fact(part.partId, CanonicalPartReadField.ToolStarted, onReadText, stringResource(R.string.canonical_started), formatTimestamp(it)) }
                        facts.finishedAtMs?.let { Fact(part.partId, CanonicalPartReadField.ToolFinished, onReadText, stringResource(R.string.canonical_finished), formatTimestamp(it)) }
                        facts.permission?.let { p ->
                            Fact(part.partId, CanonicalPartReadField.ToolPermission, onReadText, stringResource(R.string.canonical_permission_record),
                                listOfNotNull(p.rationale, p.permissionDomain, p.decision).joinToString(" · "))
                        }
                        facts.preview?.takeIf { it != output }?.let {
                            Fact(part.partId, CanonicalPartReadField.ToolPreview, onReadText, stringResource(R.string.canonical_preview), it, code = true)
                        }
                        facts.summary?.takeIf { it.isNotBlank() && output.isNotBlank() && it != output && it != facts.preview }?.let {
                            Fact(part.partId, CanonicalPartReadField.ToolPreview, onReadText, stringResource(R.string.canonical_preview), it)
                        }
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
                            Icon(NolaIcons.Info, stringResource(R.string.canonical_details), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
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
private fun ToolStatusVisualIcon(visualKind: ToolStatusVisualKind) {
    val icon = when (visualKind) {
        ToolStatusVisualKind.Running -> NolaIcons.Clock
        ToolStatusVisualKind.Completed -> NolaIcons.CheckCircle
        ToolStatusVisualKind.Failed -> NolaIcons.Error
        ToolStatusVisualKind.Waiting -> NolaIcons.Warning
        ToolStatusVisualKind.Neutral -> return
    }
    Icon(icon, contentDescription = null, modifier = Modifier.size(12.dp), tint = visualKind.tintColor())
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
    // The check already says that it worked, as on the Mac.
    if (visualKind == ToolStatusVisualKind.Completed) {
        Icon(NolaIcons.CheckCircle, contentDescription = label, modifier = Modifier.size(16.dp), tint = color)
        return
    }
    Row(
        Modifier.widthIn(max = 180.dp).clip(RoundedCornerShape(NolaRadius.xs)).background(color.copy(alpha = 0.14f))
            .padding(horizontal = 7.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        ToolStatusVisualIcon(visualKind)
        Text(label, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

internal data class AndroidInlinePreviewRequest(
    val uri: String, val mimeType: String?, val title: String, val sizeBytes: Int = -1,
)

internal val LocalAndroidAttachmentPreview = staticCompositionLocalOf<((AndroidInlinePreviewRequest) -> Unit)?> { null }
internal typealias NolaImageLoader = suspend (uri: String, artifactId: String?) -> ByteArray?
internal val LocalNolaImageLoader = staticCompositionLocalOf<NolaImageLoader?> { null }
internal typealias NolaVideoLoader = suspend (uri: String, artifactId: String?, mimeType: String?) -> File?
internal val LocalNolaVideoLoader = staticCompositionLocalOf<NolaVideoLoader?> { null }

internal fun canPreviewAttachmentUri(uriString: String): Boolean {
    val trimmed = uriString.trim()
    return trimmed.isNotEmpty() && (isExternalAnswerSource(trimmed) || trimmed.startsWith("data:image/", true) ||
        trimmed.startsWith("content://", true) || trimmed.startsWith("file:", true) || trimmed.startsWith("/"))
}

private fun stageForFileProviderIfNeeded(context: Context, file: File): File {
    val authority = "${context.packageName}.fileprovider"
    if (runCatching { FileProvider.getUriForFile(context, authority, file) }.isSuccess) return file
    val canonical = runCatching { file.canonicalFile }.getOrElse { file }
    val noBackupRoot = runCatching { context.noBackupFilesDir.canonicalFile }.getOrNull()
    val filesRoot = runCatching { context.filesDir.canonicalFile }.getOrNull()
    val cacheRoot = runCatching { context.cacheDir.canonicalFile }.getOrNull()
    val owned = listOfNotNull(noBackupRoot, filesRoot, cacheRoot)
        .any { root -> canonical.path.startsWith(root.path + File.separator) }
    if (!owned || !canonical.isFile) return file
    val safeName = canonical.name.replace(Regex("[^A-Za-z0-9._-]"), "_").ifBlank { "artifact" }
    val keyHash = canonical.path.hashCode().toUInt().toString(16)
    val exportDir = File(context.cacheDir, "export/opened-artifacts/$keyHash").apply { mkdirs() }
    val staged = File(exportDir, safeName)
    if (!staged.exists() || staged.length() != canonical.length() || staged.lastModified() < canonical.lastModified()) {
        val part = File.createTempFile("open-", ".part", exportDir)
        try {
            canonical.inputStream().use { input -> part.outputStream().use { output -> input.copyTo(output) } }
            part.renameTo(staged)
        } finally {
            if (part.exists()) part.delete()
        }
    }
    return staged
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
                val shareable = stageForFileProviderIfNeeded(context, File(path))
                FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", shareable)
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
private const val VIDEO_MAX_BYTES = 256L * 1024 * 1024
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

internal fun isVideoPreviewUri(uriString: String, mimeType: String?): Boolean {
    if (mimeType?.trim()?.lowercase(Locale.ROOT)?.startsWith("video/") == true) return true
    val lowerUri = uriString.trim().lowercase(Locale.ROOT).substringBefore('?').substringBefore('#')
    return VIDEO_EXTENSIONS.any { lowerUri.endsWith(it) }
}

internal fun isVideoArtifact(artifact: PartArtifact): Boolean = isVideoPreviewUri(artifact.uri, artifact.mimeType)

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
    // Order: [en, zh-Hans, zh-Hant, ja, ko, de, es, fr, ru, pt-BR, ar, it, hi, id]
    "photos" to arrayOf("Photos", "照片", "相片", "写真", "사진", "Fotos", "Fotos", "Photos", "Фото", "Fotos", "الصور", "Foto", "फ़ोटो", "Foto"),
    "share" to arrayOf("Share", "分享", "分享", "共有", "공유", "Teilen", "Compartir", "Partager", "Поделиться", "Compartilhar", "مشاركة", "Condividi", "साझा करें", "Bagikan"),
    "saved" to arrayOf("Saved to gallery", "已保存到相册", "已儲存至相簿", "写真に保存しました", "갤러리에 저장됨", "In Galerie gespeichert", "Guardado en la galería", "Enregistré dans la galerie", "Сохранено в галерею", "Salvo na galeria", "تم الحفظ في المعرض", "Salvato nella galleria", "गैलरी में सहेजा गया", "Disimpan ke galeri"),
    "save_failed" to arrayOf("Could not save image", "无法保存图片", "無法儲存圖片", "画像を保存できませんでした", "이미지를 저장할 수 없습니다", "Bild konnte nicht gespeichert werden", "No se pudo guardar la imagen", "Impossible d'enregistrer l'image", "Не удалось сохранить изображение", "Não foi possível salvar a imagem", "تعذر حفظ الصورة", "Impossibile salvare l'immagine", "छवि सहेजी नहीं जा सकी", "Tidak dapat menyimpan gambar"),
    "share_failed" to arrayOf("Could not share image", "无法分享图片", "無法分享圖片", "画像を共有できませんでした", "이미지를 공유할 수 없습니다", "Bild konnte nicht geteilt werden", "No se pudo compartir la imagen", "Impossible de partager l'image", "Не удалось поделиться изображением", "Não foi possível compartilhar a imagem", "تعذرت مشاركة الصورة", "Impossibile condividere l'immagine", "छवि साझा नहीं की जा सकी", "Tidak dapat membagikan gambar"),
    "load_failed" to arrayOf("Failed to load image. Tap to retry", "图片加载失败，点击重试", "圖片載入失敗，點擊重試", "画像を読み込めませんでした。タップして再試行", "이미지를 불러올 수 없습니다. 탭하여 다시 시도", "Bild konnte nicht geladen werden. Tippen zum Wiederholen", "Error al cargar la imagen. Toca para reintentar", "Échec du chargement de l'image. Appuyer pour réessayer", "Не удалось загрузить изображение. Нажмите для повтора", "Falha ao carregar imagem. Toque para tentar novamente", "فشل تحميل الصورة. اضغط لإعادة المحاولة", "Impossibile caricare l'immagine. Tocca per riprovare", "छवि लोड नहीं हो सकी। पुनः प्रयास करने के लिए टैप करें", "Gagal memuat gambar. Ketuk untuk mencoba lagi"),
    "video_loading" to arrayOf("Loading video…", "正在加载视频…", "正在載入影片…", "動画を読み込み中…", "동영상을 불러오는 중…", "Video wird geladen…", "Cargando vídeo…", "Chargement de la vidéo…", "Загрузка видео…", "Carregando vídeo…", "جارٍ تحميل الفيديو…", "Caricamento video…", "वीडियो लोड हो रहा है…", "Memuat video…"),
    "video_load_failed" to arrayOf("Failed to load video. Tap to retry", "视频加载失败，点击重试", "影片載入失敗，點擊重試", "動画を読み込めませんでした。タップして再試行", "동영상을 불러올 수 없습니다. 탭하여 다시 시도", "Video konnte nicht geladen werden. Tippen zum Wiederholen", "Error al cargar el vídeo. Toca para reintentar", "Échec du chargement de la vidéo. Appuyer pour réessayer", "Не удалось загрузить видео. Нажмите для повтора", "Falha ao carregar vídeo. Toque para tentar novamente", "فشل تحميل الفيديو. اضغط لإعادة المحاولة", "Impossibile caricare il video. Tocca per riprovare", "वीडियो लोड नहीं हो सका। पुनः प्रयास करने के लिए टैप करें", "Gagal memuat video. Ketuk untuk mencoba lagi"),
    "video_save_failed" to arrayOf("Could not save video", "无法保存视频", "無法儲存影片", "動画を保存できませんでした", "동영상을 저장할 수 없습니다", "Video konnte nicht gespeichert werden", "No se pudo guardar el vídeo", "Impossible d'enregistrer la vidéo", "Не удалось сохранить видео", "Não foi possível salvar o vídeo", "تعذر حفظ الفيديو", "Impossibile salvare il video", "वीडियो सहेजा नहीं जा सका", "Tidak dapat menyimpan video"),
    "video_share_failed" to arrayOf("Could not share video", "无法分享视频", "無法分享影片", "動画を共有できませんでした", "동영상을 공유할 수 없습니다", "Video konnte nicht geteilt werden", "No se pudo compartir el vídeo", "Impossible de partager la vidéo", "Не удалось поделиться видео", "Não foi possível compartilhar o vídeo", "تعذرت مشاركة الفيديو", "Impossibile condividere il video", "वीडियो साझा नहीं किया जा सका", "Tidak dapat membagikan video"),
    "fullscreen" to arrayOf("Full screen", "全屏播放", "全螢幕播放", "全画面表示", "전체 화면", "Vollbild", "Pantalla completa", "Plein écran", "На весь экран", "Tela cheia", "ملء الشاشة", "Schermo intero", "पूर्ण स्क्रीन", "Layar penuh"),
)

internal fun nolaImageActionLabel(key: String, locale: Locale = Locale.getDefault()): String {
    val row = IMAGE_ACTION_LABELS[key] ?: return key
    val idx = when (locale.language.lowercase(Locale.ROOT)) {
        "zh" -> if (locale.script.equals("Hant", true) || locale.country.uppercase(Locale.ROOT) in setOf("TW", "HK", "MO")) 2 else 1
        "ja" -> 3; "ko" -> 4; "de" -> 5; "es" -> 6; "fr" -> 7; "ru" -> 8
        "pt" -> 9; "ar" -> 10; "it" -> 11; "hi" -> 12; "id", "in" -> 13; else -> 0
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
        }, nolaImageActionLabel("share", context.resources.configuration.locales[0] ?: Locale.getDefault())).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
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
                        val activeLoc = context.resources.configuration.locales[0] ?: Locale.getDefault()
                        Toast.makeText(context, nolaImageActionLabel(if (ok) "saved" else "save_failed", activeLoc), Toast.LENGTH_SHORT).show()
                    }
                }) { if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Color.White) else Icon(NolaIcons.Download, stringResource(R.string.common_save), tint = Color.White) }
                LightboxCircleButton(onClick = {
                    scope.launch { if (!shareImageViaFileProvider(context, bitmap, rawBytes, title, mimeType)) Toast.makeText(context, nolaImageActionLabel("share_failed", context.resources.configuration.locales[0] ?: Locale.getDefault()), Toast.LENGTH_SHORT).show() }
                }) { Icon(NolaIcons.Share, nolaImageActionLabel("share", LocalConfiguration.current.locales[0] ?: Locale.getDefault()), tint = Color.White) }
                LightboxCircleButton(onClick = onDismiss) { Icon(NolaIcons.Close, stringResource(R.string.common_close), tint = Color.White) }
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

/** The file gets its name when it is complete: half a video must never look like a finished one. */
internal suspend fun saveVideo(input: java.io.InputStream, target: File): File? {
    val part = File.createTempFile("video", ".part", target.parentFile)
    try {
        var total = 0L
        part.outputStream().use { out ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                currentCoroutineContext().ensureActive()
                val read = input.read(buffer)
                if (read < 0) break
                total += read
                if (total > VIDEO_MAX_BYTES) return null
                out.write(buffer, 0, read)
            }
        }
        return target.takeIf { total > 0L && part.renameTo(it) }
    } finally { part.delete() }
}

private suspend fun saveVideoToGallery(context: Context, file: File, title: String, mimeType: String?): Boolean = withContext(Dispatchers.IO) {
    runCatching {
        if (!file.isFile || file.length() <= 0L) return@runCatching false
        val lowerExt = file.extension.lowercase(Locale.ROOT).takeIf { it in setOf("mp4", "m4v", "mov", "webm") } ?: "mp4"
        val resolvedMime = mimeType?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.startsWith("video/") } ?: when (lowerExt) {
            "webm" -> "video/webm"
            "mov" -> "video/quicktime"
            else -> "video/mp4"
        }
        val finalName = sanitizeImageFileName(title.ifBlank { file.name }, lowerExt)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Video.Media.DISPLAY_NAME, finalName)
                put(MediaStore.Video.Media.MIME_TYPE, resolvedMime)
                put(MediaStore.Video.Media.RELATIVE_PATH, "${Environment.DIRECTORY_MOVIES}/Nola")
                put(MediaStore.Video.Media.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, values) ?: return@runCatching false
            try {
                resolver.openOutputStream(uri)?.use { out ->
                    file.inputStream().use { input -> input.copyTo(out) }
                    out.flush()
                } ?: return@runCatching false
                values.clear(); values.put(MediaStore.Video.Media.IS_PENDING, 0)
                resolver.update(uri, values, null, null)
                true
            } catch (e: Throwable) {
                resolver.delete(uri, null, null); throw e
            }
        } else {
            @Suppress("DEPRECATION")
            val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MOVIES), "Nola").apply { mkdirs() }
            val outFile = File(dir, finalName)
            file.copyTo(outFile, overwrite = true)
            true
        }
    }.getOrDefault(false)
}

private suspend fun shareVideoViaFileProvider(context: Context, file: File, title: String, mimeType: String?): Boolean = withContext(Dispatchers.IO) {
    runCatching {
        if (!file.isFile || file.length() <= 0L) return@runCatching false
        val lowerExt = file.extension.lowercase(Locale.ROOT).takeIf { it in setOf("mp4", "m4v", "mov", "webm") } ?: "mp4"
        val resolvedMime = mimeType?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.startsWith("video/") } ?: "video/mp4"
        val sharedFile = File(File(context.cacheDir, "shared-videos").apply { mkdirs() }, sanitizeImageFileName(title.ifBlank { file.name }, lowerExt))
        if (file.canonicalPath != sharedFile.canonicalPath) file.copyTo(sharedFile, overwrite = true)
        val contentUri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", sharedFile)
        val chooser = Intent.createChooser(Intent(Intent.ACTION_SEND).apply {
            type = resolvedMime; putExtra(Intent.EXTRA_STREAM, contentUri); addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }, nolaImageActionLabel("share", context.resources.configuration.locales[0] ?: Locale.getDefault())).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
        withContext(Dispatchers.Main) { context.startActivity(chooser) }; true
    }.getOrDefault(false)
}

@Composable
internal fun NolaFullscreenVideoDialog(
    file: File,
    title: String = "",
    mimeType: String? = null,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var saving by remember { mutableStateOf(false) }

    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    VideoView(ctx).apply {
                        val controller = MediaController(ctx)
                        controller.setAnchorView(this)
                        setMediaController(controller)
                        setVideoURI(Uri.fromFile(file))
                        setOnPreparedListener { mp ->
                            mp.isLooping = false
                            start()
                        }
                    }
                },
                onRelease = { view -> runCatching { view.stopPlayback() } },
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
                        val ok = saveVideoToGallery(context, file, title, mimeType); saving = false
                        val activeLoc = context.resources.configuration.locales[0] ?: Locale.getDefault()
                        Toast.makeText(context, nolaImageActionLabel(if (ok) "saved" else "video_save_failed", activeLoc), Toast.LENGTH_SHORT).show()
                    }
                }) { if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Color.White) else Icon(NolaIcons.Download, stringResource(R.string.common_save), tint = Color.White) }
                LightboxCircleButton(onClick = {
                    scope.launch {
                        if (!shareVideoViaFileProvider(context, file, title, mimeType)) {
                            Toast.makeText(context, nolaImageActionLabel("video_share_failed", context.resources.configuration.locales[0] ?: Locale.getDefault()), Toast.LENGTH_SHORT).show()
                        }
                    }
                }) { Icon(NolaIcons.Share, nolaImageActionLabel("share", LocalConfiguration.current.locales[0] ?: Locale.getDefault()), tint = Color.White) }
                LightboxCircleButton(onClick = onDismiss) { Icon(NolaIcons.Close, stringResource(R.string.common_close), tint = Color.White) }
            }
        }
    }
}

@Composable
private fun ArtifactCard(artifact: PartArtifact) {
    val context = LocalContext.current
    val inlinePreview = LocalAndroidAttachmentPreview.current
    val imageLoader = LocalNolaImageLoader.current
    val videoLoader = LocalNolaVideoLoader.current
    val canOpen = canPreviewAttachmentUri(artifact.uri)
    val openInInspectorOrExternal = {
        when (resolveAttachmentPreviewTarget(artifact.uri, hasInlineInspector = inlinePreview != null)) {
            AttachmentPreviewTarget.InlineInspector -> inlinePreview?.invoke(AndroidInlinePreviewRequest(artifact.uri, artifact.mimeType, artifact.name))
            AttachmentPreviewTarget.ExternalBrowser -> openAttachmentPreview(context, artifact.uri, artifact.mimeType, artifact.name)
            AttachmentPreviewTarget.Unsupported -> Unit
        }
    }
    val isImage = isImageArtifact(artifact)
    val isVideo = isVideoArtifact(artifact)
    var previewBytes by remember(artifact.uri, imageLoader) { mutableStateOf<ByteArray?>(null) }
    var previewBitmap by remember(artifact.uri, imageLoader) { mutableStateOf<Bitmap?>(null) }
    var showLightbox by remember(artifact.uri) { mutableStateOf(false) }

    var videoFile by remember(artifact.uri, videoLoader) { mutableStateOf<File?>(null) }
    var videoLoading by remember(artifact.uri, videoLoader) { mutableStateOf(false) }
    var videoLoadFailed by remember(artifact.uri, videoLoader) { mutableStateOf(false) }
    var videoReloadToken by remember(artifact.uri) { mutableIntStateOf(0) }
    var showVideoDialog by remember(artifact.uri) { mutableStateOf(false) }

    if (canOpen && isImage) {
        LaunchedEffect(artifact.uri, imageLoader) {
            val bytes = loadArtifactImageBytes(context, artifact.uri, imageLoader, artifact.name)
            previewBytes = bytes
            previewBitmap = bytes?.let { withContext(Dispatchers.IO) { decodeDownsampledBitmap(it) } }
        }
    }
    if (isVideo) {
        LaunchedEffect(artifact.uri, videoLoader, videoReloadToken) {
            videoLoading = true
            videoLoadFailed = false
            val resolved = withContext(Dispatchers.IO) {
                val localPath = localFilePathFromUri(artifact.uri)?.let(::File)?.takeIf { it.isFile && it.length() > 0L }
                localPath ?: runCatching { videoLoader?.invoke(artifact.uri, artifact.name, artifact.mimeType) }.getOrNull()
            }
            videoFile = resolved
            videoLoading = false
            videoLoadFailed = resolved == null
        }
    }
    if (showLightbox) previewBitmap?.let {
        NolaFullscreenImageLightbox(it, previewBytes, artifact.name, artifact.mimeType) { showLightbox = false }
    }
    if (showVideoDialog) videoFile?.let { file ->
        NolaFullscreenVideoDialog(file, artifact.name, artifact.mimeType) { showVideoDialog = false }
    }
    val activeLocale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        previewBitmap?.let { bitmap ->
            Image(
                bitmap.asImageBitmap(), artifact.name,
                Modifier.fillMaxWidth().heightIn(max = 220.dp).clip(RoundedCornerShape(NolaRadius.sm)).clickable(role = Role.Button) { showLightbox = true },
                contentScale = ContentScale.Fit,
            )
        }
        if (isVideo) {
            val file = videoFile
            when {
                file != null -> {
                    Box(
                        Modifier.fillMaxWidth().height(200.dp).clip(RoundedCornerShape(NolaRadius.sm))
                            .background(Color.Black).clickable(role = Role.Button) { showVideoDialog = true },
                        contentAlignment = Alignment.Center,
                    ) {
                        AndroidView(
                            modifier = Modifier.fillMaxSize(),
                            factory = { ctx ->
                                VideoView(ctx).apply {
                                    setVideoURI(Uri.fromFile(file))
                                    setOnPreparedListener { mp ->
                                        mp.isLooping = false
                                        runCatching { seekTo(1) }
                                    }
                                }
                            },
                            onRelease = { view -> runCatching { view.stopPlayback() } },
                        )
                        Box(
                            Modifier.size(48.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.56f)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(NolaIcons.Play, contentDescription = nolaImageActionLabel("fullscreen", activeLocale), tint = Color.White, modifier = Modifier.size(24.dp))
                        }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        TextButton(onClick = { showVideoDialog = true }) {
                            Icon(NolaIcons.Expand, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text(nolaImageActionLabel("fullscreen", activeLocale))
                        }
                    }
                }
                videoLoading -> {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm))
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                        Text(nolaImageActionLabel("video_loading", activeLocale), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                videoLoadFailed -> {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm))
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                            .clickable(role = Role.Button) { videoReloadToken++ }
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(NolaIcons.Refresh, contentDescription = null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
                        Text(nolaImageActionLabel("video_load_failed", activeLocale), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
        val titleModifier = if (canOpen || videoFile != null) Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) {
            when {
                videoFile != null -> showVideoDialog = true
                previewBitmap != null -> showLightbox = true
                else -> openInInspectorOrExternal()
            }
        } else Modifier
        Text(artifact.name, titleModifier, style = MaterialTheme.typography.labelMedium,
            color = if (canOpen || videoFile != null) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
        listOfNotNull(attachmentTypeLabel(artifact.name, artifact.mimeType), artifact.operation).filter { it.isNotBlank() }.joinToString(" · ")
            .takeIf { it.isNotEmpty() }?.let { Text(it, style = MaterialTheme.typography.labelSmall) }
    }
}

@Composable
private fun PartCard(content: @Composable () -> Unit) {
    Column(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f), RoundedCornerShape(NolaRadius.md))
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f), RoundedCornerShape(NolaRadius.md)).padding(12.dp),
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

/** Shows that the reply is still being written. The line below it says what is happening. */
@Composable
internal fun ReplyLiveDot(responding: Boolean, note: String? = null) {
    val transition = androidx.compose.animation.core.rememberInfiniteTransition(label = "assistantHeaderPulse")
    val pulse by transition.animateFloat(
        initialValue = 0.55f,
        targetValue = 1.0f,
        animationSpec = androidx.compose.animation.core.infiniteRepeatable(
            animation = androidx.compose.animation.core.tween(900),
            repeatMode = androidx.compose.animation.core.RepeatMode.Reverse,
        ),
        label = "dotAlpha",
    )
    val label = stringResource(if (responding) R.string.settings_generating else R.string.chat_thinking)
    Box(Modifier.size(12.dp).testTag("chat.assistant.processing").semantics { contentDescription = label },
        contentAlignment = Alignment.Center) {
        Box(Modifier.size(6.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primary.copy(alpha = pulse)))
    }
    if (note != null) Text(note, style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
        color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
internal fun CompactLiveToolRow(
    title: String,
    target: String?,
    running: Boolean,
    failed: Boolean = false,
    cancelled: Boolean = false,
) {
    val dotColor = when {
        running -> MaterialTheme.colorScheme.primary
        failed -> MaterialTheme.colorScheme.error
        cancelled -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)
        else -> NolaColors.success
    }
    Row(
        Modifier.fillMaxWidth().defaultMinSize(minHeight = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (running) {
            val transition = androidx.compose.animation.core.rememberInfiniteTransition(label = "liveToolPulse")
            val alpha by transition.animateFloat(
                initialValue = 0.45f,
                targetValue = 1.0f,
                animationSpec = androidx.compose.animation.core.infiniteRepeatable(
                    animation = androidx.compose.animation.core.tween(750),
                    repeatMode = androidx.compose.animation.core.RepeatMode.Reverse,
                ),
                label = "toolAlpha",
            )
            Box(Modifier.size(7.dp).clip(CircleShape).background(dotColor.copy(alpha = alpha)))
        } else {
            Icon(
                imageVector = when {
                    failed -> NolaIcons.Warning
                    cancelled -> NolaIcons.Close
                    else -> NolaIcons.CheckCircle
                },
                contentDescription = null,
                tint = dotColor,
                modifier = Modifier.size(13.dp),
            )
        }
        Text(
            title,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = if (running) FontWeight.Medium else FontWeight.Normal,
            color = if (running) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (!target.isNullOrBlank()) {
            Text(
                target,
                Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.labelSmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
