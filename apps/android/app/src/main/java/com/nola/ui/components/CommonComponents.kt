package com.nola.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.ExpandLess

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.draw.drawBehind
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.CheckCircle
import android.content.ClipData
import android.content.ClipboardManager
import android.widget.Toast
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberTooltipState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.runtime.Composable


import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.util.hostToolContainsSensitiveData
import com.nola.util.httpToolUriOrNull
import com.nola.util.redactHostToolText
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL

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
        IconButton(
            onClick = onClick,
            modifier = modifier,
            enabled = enabled,
            interactionSource = interactionSource,
            content = content,
        )
    }
}

internal fun openableToolUri(raw: String?): String? {
    return httpToolUriOrNull(raw)
}

private const val HOST_TOOL_SCREENSHOT_MAX_BYTES = 5 * 1024 * 1024

private data class HostToolScreenshotLoad(
    val loading: Boolean = true,
    val bitmap: Bitmap? = null
)

internal fun hostToolStatusStringRes(status: String, error: Boolean): Int? {
    val normalized = status.trim().lowercase()
    return when {
        normalized == "permission_required" || normalized == "permissionrequired" || normalized == "waiting_for_permission" -> R.string.chat_host_tool_status_permission_required
        normalized == "running" -> R.string.chat_host_tool_status_running
        error || normalized == "error" || normalized == "failed" -> R.string.chat_host_tool_status_failed
        normalized == "cancelled" || normalized == "canceled" -> R.string.canonical_cancelled
        normalized == "pending" -> R.string.canonical_pending
        normalized == "waiting_for_input" -> R.string.canonical_waiting_input
        normalized == "sealed" -> R.string.canonical_sealed
        normalized == "skipped" -> R.string.scheduled_result_skipped
        normalized.isEmpty() || normalized == "unknown" -> R.string.chat_cache_unknown
        normalized == "done" || normalized == "completed" || normalized == "complete" ||
            normalized == "finished" || normalized == "succeeded" || normalized == "success" ->
            R.string.chat_host_tool_status_succeeded
        else -> null
    }
}

internal fun hostToolDisplayNameStringRes(toolName: String): Int? {
    val normalized = toolName.trim().lowercase().replace(Regex("[\\s-]+"), "_")
    return when (normalized) {
        "bash", "shell", "run_command", "execute_command", "bash_command_review",
        "bash_background_status", "bash_background_wait", "bash_background_stop", "terminal_input" -> R.string.chat_host_tool_name_command
        "pty_exec" -> R.string.chat_host_tool_name_pty_exec
        "pty_write" -> R.string.chat_host_tool_name_pty_write
        "pty_screenshot" -> R.string.chat_host_tool_name_pty_screenshot
        "pty_close" -> R.string.chat_host_tool_name_pty_close
        "read_file", "read_text_file", "read_many_files", "notebook_read", "file_outline",
        "read_symbol", "device_read_file" -> R.string.chat_host_tool_name_read_file
        "write_file", "create_file", "device_write_file" -> R.string.chat_host_tool_name_write_file
        "edit_file", "edit_file_lines", "multi_edit_file", "notebook_edit", "apply_patch",
        "replace_text", "replace_symbol_body", "replace_in_files", "rename_symbol", "format_files",
        "move_file" -> R.string.chat_host_tool_name_edit_file
        "delete_file", "remove_file" -> R.string.chat_host_tool_name_delete_file
        "list_dir", "list_directory", "file_tree", "find_files", "find_up" -> R.string.chat_host_tool_name_list_folder
        "project_overview", "repo_map" -> R.string.chat_host_tool_name_project_overview
        "grep", "glob", "search_files", "ripgrep", "code_search", "workspace_symbols",
        "symbol_search", "implementation_search", "code_navigation", "language_service_query", "language_service_list", "call_graph", "failure_context",
        "failure_triage", "file_dependencies", "related_files", "document_search" -> R.string.chat_host_tool_name_search_files
        "workspace_status", "code_diagnostics", "coding_conventions", "instruction_context",
        "agent_context", "command_context", "agent_config_context", "ci_context",
        "context_pack", "focused_context", "impact_analysis", "validation_plan",
        "test_context", "format_plan", "verification_review", "handoff_context", "workspace_checkpoint" -> R.string.chat_host_tool_name_workspace
        "git_diff", "change_review", "diff_review", "changed_symbols", "git_history", "git_blame",
        "git_show" -> R.string.chat_host_tool_name_changes
        "web_search" -> R.string.chat_host_tool_name_web_search
        "web_fetch", "fetch_url" -> R.string.chat_host_tool_name_web_read
        "github_skill_find", "device_github_skill_find" -> R.string.chat_tool_find_github_skill
        "device_github_skill_install" -> R.string.chat_tool_install_skill_device
        "github_skill_install" -> R.string.chat_tool_install_skill_host
        "device_skill_read_resource" -> R.string.chat_tool_read_skill_file
        "tool_search" -> R.string.chat_host_tool_name_search_tools
        "tool_output", "tool_output_list", "tool_output_read", "tool_output_search", "tool_output_find" -> R.string.chat_host_tool_name_read_output
        "memory_save", "memory_search" -> R.string.chat_host_tool_name_memory
        "delegate_expert" -> R.string.chat_host_tool_name_expert
        "spawn_agent", "nola_orchestrate" -> R.string.chat_host_tool_name_subtask
        "list_tasks", "read_task", "wait_task", "stop_task" -> R.string.chat_host_tool_name_background
        "propose_agent_plan", "update_agent_todos", "agent_plan_file" -> R.string.chat_host_tool_name_plan
        "system_time" -> R.string.chat_host_tool_name_time
        "device_clipboard_read", "device_clipboard_write" -> R.string.chat_host_tool_name_clipboard
        "device_search_calendar_events", "search_calendar_events" -> R.string.chat_host_tool_name_search_calendar
        "device_create_calendar_event", "create_calendar_event" -> R.string.chat_host_tool_name_create_calendar_event
        "search_reminders" -> R.string.chat_host_tool_name_search_reminders
        "create_reminder" -> R.string.chat_host_tool_name_create_reminder
        "update_reminder" -> R.string.chat_host_tool_name_update_reminder
        "device_get_location" -> R.string.chat_host_tool_name_location
        "skill", "skill_context" -> R.string.chat_host_tool_name_skill
        else -> when {
            normalized.startsWith("chrome_") || normalized.startsWith("browser_") -> R.string.chat_host_tool_name_browser
            normalized.startsWith("computer_") -> R.string.chat_host_tool_name_computer
            normalized.startsWith("skill_") -> R.string.chat_host_tool_name_skill
            normalized.startsWith("mcp_") -> R.string.chat_host_tool_name_mcp
            normalized.startsWith("background_") -> R.string.chat_host_tool_name_background
            else -> {
                val coreCategory = runCatching {
                    com.nola.core.AgentCoreNative.nativeToolMetadata(normalized.toByteArray(Charsets.UTF_8))
                        ?.toString(Charsets.UTF_8)
                        ?.let { kotlinx.serialization.json.Json.parseToJsonElement(it) as? kotlinx.serialization.json.JsonObject }
                        ?.get("display_category")?.let { (it as? kotlinx.serialization.json.JsonPrimitive)?.content }
                }.getOrNull()
                when (coreCategory) {
                    "read_output" -> R.string.chat_host_tool_name_read_output
                    "search_tools" -> R.string.chat_host_tool_name_search_tools
                    "web_search" -> R.string.chat_host_tool_name_web_search
                    "web_read" -> R.string.chat_host_tool_name_web_read
                    "memory" -> R.string.chat_host_tool_name_memory
                    "subtask" -> R.string.chat_host_tool_name_subtask
                    else -> null
                }
            }
        }
    }
}

@Composable
internal fun hostToolDisplayName(toolName: String, title: String? = null): String {
    BuiltinToolNames.label(toolName, title, LocalConfiguration.current.locales[0])?.let { return it }
    if (!title.isNullOrBlank() && title != toolName) return title
    val normalized = toolName.trim()
    val resource = hostToolDisplayNameStringRes(normalized)
    return when {
        resource != null -> stringResource(resource)
        normalized.isBlank() -> stringResource(R.string.chat_host_tool_name_generic)
        else -> stringResource(R.string.chat_host_tool_name_unknown_format, normalized)
    }
}

internal fun hostToolIsBrowserTool(toolName: String): Boolean {
    val normalized = toolName.trim()
    return normalized.startsWith("chrome_native_")
}

internal fun hostToolIsComputerTool(toolName: String): Boolean {
    return toolName.trim().startsWith("computer_")
}

internal fun hostToolShouldShowComputerScreenshotHint(
    toolName: String,
    containsSensitiveData: Boolean,
    screenshotUri: String?
): Boolean {
    return !containsSensitiveData && screenshotUri != null && hostToolIsComputerTool(toolName)
}

@Composable
private fun hostToolStatusText(status: String, error: Boolean): String {
    val resId = hostToolStatusStringRes(status, error)
    if (resId != null) return stringResource(resId)

    return status.trim()
}

internal enum class HostToolVisualKind {
    Running,
    Completed,
    Failed,
    PermissionRequired,
    Neutral,
}

internal fun resolveHostToolVisualKind(status: String, error: Boolean): HostToolVisualKind {
    return when (hostToolStatusStringRes(status, error)) {
        R.string.chat_host_tool_status_running -> HostToolVisualKind.Running
        R.string.chat_host_tool_status_permission_required -> HostToolVisualKind.PermissionRequired
        R.string.chat_host_tool_status_failed -> HostToolVisualKind.Failed
        R.string.chat_host_tool_status_succeeded -> HostToolVisualKind.Completed
        else -> HostToolVisualKind.Neutral
    }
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
    if (finished || userChangedExpansion) current else true

internal val ThinkingBodyVisibleCharactersKey = SemanticsPropertyKey<Int>("ThinkingBodyVisibleCharacters")

@Composable
private fun WaitingForReply(modifier: Modifier) {
    val ink = MaterialTheme.colorScheme.onSurfaceVariant
    val phase = if (android.animation.ValueAnimator.areAnimatorsEnabled()) {
        rememberInfiniteTransition(label = "waiting").animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(1260, easing = androidx.compose.animation.core.LinearEasing)),
            label = "waiting-wave",
        )
    } else null
    androidx.compose.foundation.Canvas(
        modifier = modifier.padding(vertical = 6.dp).size(20.dp, 12.dp),
        contentDescription = stringResource(R.string.chat_processing),
    ) {
        // Read animation state while drawing, without recomposing the transcript.
        repeat(3) { index ->
            val wave = phase?.let {
                (0.5 + 0.5 * kotlin.math.cos((it.value - index * 0.16) * 2 * Math.PI)).toFloat()
            } ?: 0.5f
            drawCircle(
                color = ink.copy(alpha = 0.32f + 0.60f * wave),
                radius = 1.75.dp.toPx(),
                center = androidx.compose.ui.geometry.Offset(
                    (3 + index * 7).dp.toPx(), center.y + (0.5f - wave) * 2.dp.toPx()
                ),
            )
        }
    }
}

@Composable
fun ThinkingBlock(
    thinking: String,
    finished: Boolean,
    modifier: Modifier = Modifier,
    initiallyExpanded: Boolean = !finished,
) {
    val haptics = rememberNolaHaptics()
    if (thinking.isBlank()) {
        if (!finished) WaitingForReply(modifier.testTag("assistant.reasoning.block").semantics {
            this[ThinkingBodyVisibleCharactersKey] = 0
        })
        return
    }
    var expanded by remember { mutableStateOf(initiallyExpanded) }
    var userChangedExpansion by remember { mutableStateOf(false) }
    LaunchedEffect(finished) {
        // Completion must not remove content height while the user is reading.
        // Restored history still initializes collapsed above.
        expanded = thinkingExpandedAfterStatusChange(expanded, finished, userChangedExpansion)
    }
    val pulseAlpha = if (!finished) {
        val pulseTransition = rememberInfiniteTransition(label = "assistant-state-pulse")
        val animatedAlpha by pulseTransition.animateFloat(
            initialValue = 0.12f,
            targetValue = 0.28f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 1_450),
                repeatMode = RepeatMode.Reverse
            ),
            label = "assistant-state-alpha"
        )
        animatedAlpha
    } else {
        0.20f
    }
    val disclosureRotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = disclosureTween(reasoning = true),
        label = "thinking-disclosure-rotation"
    )
    val cardBackground by animateColorAsState(
        targetValue = when {
            !finished -> MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
            expanded -> MaterialTheme.colorScheme.surfaceContainerHigh
            else -> MaterialTheme.colorScheme.surfaceContainer
        },
        animationSpec = disclosureTween(reasoning = true),
        label = "thinking-card-background"
    )
    val cardBorder by animateColorAsState(
        targetValue = if (!finished) MaterialTheme.colorScheme.primary.copy(alpha = 0.38f) else NolaColors.hairlineBorder,
        animationSpec = disclosureTween(reasoning = true),
        label = "thinking-card-border"
    )
    AnimatedVisibility(
        visible = thinking.isNotEmpty(),
        modifier = modifier.testTag("assistant.reasoning.block").semantics {
            this[ThinkingBodyVisibleCharactersKey] = if (expanded) thinking.length else 0
        },
        enter = nolaDisclosureEnter(reasoning = true),
        exit = nolaDisclosureExit(reasoning = true)
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(NolaRadius.lg))
                .background(cardBackground)
                .border(
                    BorderStroke(0.75.dp, cardBorder),
                    RoundedCornerShape(NolaRadius.lg)
                )
                .padding(horizontal = 10.dp, vertical = 4.dp)
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .then(if (thinking.isBlank()) Modifier else Modifier.clickable(
                        role = androidx.compose.ui.semantics.Role.Button,
                        onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand),
                    ) {
                        haptics.selection()
                        userChangedExpansion = true
                        expanded = !expanded
                    })
                    .heightIn(min = 48.dp)
                    .padding(horizontal = 4.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (finished) {
                    Icon(
                        imageVector = Icons.Filled.AutoAwesome,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.primary.copy(alpha = 0.85f)
                    )
                } else {
                    CircularProgressIndicator(
                        modifier = Modifier.size(15.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.primary,
                        trackColor = MaterialTheme.colorScheme.primary.copy(alpha = pulseAlpha),
                    )
                }
                Spacer(modifier = Modifier.width(8.dp))
                Text(
                    text = when {
                        finished -> stringResource(R.string.thinking_process)
                        else -> stringResource(R.string.chat_thinking)
                    },
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = if (finished) {
                        MaterialTheme.colorScheme.onSurface.copy(alpha = 0.88f)
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                    modifier = Modifier.weight(1f)
                )
                if (thinking.isNotBlank()) {
                    Icon(
                        imageVector = Icons.Filled.ExpandMore,
                        contentDescription = null,
                        modifier = Modifier
                            .size(18.dp)
                            .graphicsLayer { rotationZ = disclosureRotation },
                        tint = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }
            AnimatedVisibility(
                visible = expanded && thinking.isNotBlank(),
                enter = nolaDisclosureEnter(reasoning = true),
                exit = nolaDisclosureExit(reasoning = true)
            ) {
                ThinkingBody(
                    thinking = thinking,
                    finished = finished,
                    modifier = Modifier.padding(start = 24.dp, end = 6.dp, bottom = 8.dp)
                )
            }
        }
    }
}

internal fun formatLiveThinkingPreview(
    thinking: String,
    finished: Boolean,
    maxChars: Int = 2400,
    maxLines: Int = 18
): String {
    val trimmed = thinking.trim()
    if (trimmed.isEmpty()) return ""
    if (finished) return trimmed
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
internal fun ThinkingBody(
    thinking: String,
    modifier: Modifier = Modifier,
    finished: Boolean = true
) {
    val scrollState = rememberScrollState()
    val displayText = remember(thinking, finished) { formatLiveThinkingPreview(thinking, finished) }
    var followBottom by remember { mutableStateOf(true) }
    LaunchedEffect(scrollState.isScrollInProgress, scrollState.value, scrollState.maxValue) {
        if (scrollState.isScrollInProgress) {
            followBottom = scrollState.maxValue == 0 || (scrollState.maxValue - scrollState.value) <= 24
        } else if (scrollState.maxValue > 0 && (scrollState.maxValue - scrollState.value) <= 24) {
            followBottom = true
        }
    }
    LaunchedEffect(displayText.length, finished) {
        if (!finished && followBottom && !scrollState.isScrollInProgress && scrollState.maxValue > 0) {
            scrollState.scrollTo(scrollState.maxValue)
        }
    }
    Box(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(max = if (finished) 240.dp else 180.dp)
            .verticalScroll(scrollState)
    ) {
        Text(
            text = displayText,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.88f)
        )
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
    error: Boolean = false
) {
    var expanded by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    fun openUriOrToast(uri: String) {
        runCatching { uriHandler.openUri(uri) }.onFailure {
            android.widget.Toast.makeText(
                context,
                context.getString(R.string.common_open_link_failed),
                android.widget.Toast.LENGTH_SHORT,
            ).show()
        }
    }
    val screenshotUri = openableToolUri(screenshotUrl)
    val finalUri = openableToolUri(finalUrl)
    val downloadUri = openableToolUri(downloadUrl)
    val containsSensitiveData = sensitive || hostToolContainsSensitiveData(
        argsPreview,
        resultSummary,
        detailPreview,
        fullOutputRef,
        nextAction,
        screenshotUrl,
        finalUrl,
        pageTitle,
        downloadUrl,
        downloadFilename,
        screenshotWarning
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
    val displayStatus = hostToolStatusText(status, error)
    val displayName = hostToolDisplayName(toolName)
    val icon = when (visualKind) {
        HostToolVisualKind.Failed -> Icons.Filled.Error
        HostToolVisualKind.PermissionRequired -> Icons.Filled.Warning
        HostToolVisualKind.Completed -> Icons.Filled.CheckCircle
        HostToolVisualKind.Neutral, HostToolVisualKind.Running -> hostToolIcon(toolName)
    }
    val iconGap = 8.dp
    Column(modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(role = androidx.compose.ui.semantics.Role.Button) { expanded = !expanded }
                .heightIn(min = 48.dp)
                .padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            HostToolStatusGlyph(
                icon = icon,
                tint = tint,
                running = visualKind == HostToolVisualKind.Running
            )
            Spacer(modifier = Modifier.width(iconGap))
            Column(modifier = Modifier.weight(1f)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        text = displayName,
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    Text(
                        text = displayStatus,
                        style = MaterialTheme.typography.labelSmall,
                        color = tint,
                        fontWeight = FontWeight.Medium
                    )
                }
                if (!containsSensitiveData && visibleSummary.isNotBlank()) {
                    Spacer(modifier = Modifier.height(4.dp))
                    Text(
                        text = visibleSummary,
                        style = MaterialTheme.typography.bodySmall,
                        color = if (visualKind == HostToolVisualKind.Failed) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.88f)
                        },
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
            NolaDisclosureChevron(expanded, Modifier.size(18.dp),
                stringResource(if (expanded) R.string.common_collapse else R.string.common_expand), reasoning = true)
        }
        AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(reasoning = true), exit = nolaDisclosureExit(reasoning = true)) {
            Column(Modifier.padding(start = hostToolGlyphSize + iconGap)) {
                if (!containsSensitiveData) {
                    ToolPayloadPanel(redactedDetail.ifBlank { visibleSummary }, visibleArgs, visualKind == HostToolVisualKind.Failed)
                    if (fileSummary.isNotBlank() && (fileSummary != visibleSummary || redactedDetail.isNotBlank())) {
                        HostToolDetailBlock(stringResource(R.string.chat_host_tool_files), fileSummary)
                    }
                }
                if (!containsSensitiveData && visibleFullOutputRef.isNotBlank()) {
                    HostToolDetailBlock(
                        title = stringResource(R.string.chat_host_tool_full_output),
                        text = visibleFullOutputRef
                    )
                }
                if (!containsSensitiveData && recoveryGuidance.isNotBlank()) {
                    HostToolDetailBlock(
                        title = stringResource(R.string.chat_host_tool_recovery_title),
                        text = recoveryGuidance
                    )
                }
                if (redactedScreenshotWarning != null) {
                    Spacer(modifier = Modifier.height(4.dp))
                    Text(
                        text = stringResource(R.string.chat_host_tool_screenshot_warning, redactedScreenshotWarning),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.tertiary
                    )
                }
                if (containsSensitiveData) {
                    Spacer(modifier = Modifier.height(6.dp))
                    Text(
                        text = stringResource(R.string.chat_host_tool_sensitive_result_hidden),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.tertiary
                    )
                }
                if (hostToolShouldShowComputerScreenshotHint(toolName, containsSensitiveData, screenshotUri)) {
                    Spacer(modifier = Modifier.height(6.dp))
                    Text(
                        text = stringResource(R.string.chat_host_tool_computer_screenshot_hint),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
                if (!containsSensitiveData && screenshotUri != null) {
                    Spacer(modifier = Modifier.height(8.dp))
                    HostToolScreenshotPreview(
                        screenshotUri = screenshotUri,
                        onOpen = { openUriOrToast(screenshotUri) }
                    )
                }
                if (!containsSensitiveData && (screenshotUri != null || finalUri != null || downloadUri != null)) {
                    Spacer(modifier = Modifier.height(6.dp))
                    @OptIn(ExperimentalLayoutApi::class)
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        if (screenshotUri != null) {
                            TextButton(
                                onClick = { openUriOrToast(screenshotUri) }
                            ) {
                                Text(
                                    text = stringResource(R.string.chat_host_tool_open_screenshot),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                        if (finalUri != null) {
                            TextButton(
                                onClick = { openUriOrToast(finalUri) }
                            ) {
                                Text(
                                    text = pageTitle?.takeIf { it.isNotBlank() } ?: stringResource(R.string.chat_host_tool_open_url),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                        if (downloadUri != null) {
                            TextButton(
                                onClick = { openUriOrToast(downloadUri) }
                            ) {
                                Text(
                                    text = downloadFilename?.takeIf { it.isNotBlank() }
                                        ?: stringResource(R.string.chat_host_tool_open_download),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ToolPayloadPanel(
    output: String,
    input: String,
    failed: Boolean,
    onRead: ((Boolean, String, String) -> Unit)? = null,
) {
    if (output.isBlank() && input.isBlank()) return
    var inputSelected by remember { mutableStateOf(false) }
    val showInput = output.isBlank() || (inputSelected && input.isNotBlank())
    val content = if (showInput) input else output
    val labels = listOf(stringResource(R.string.chat_host_tool_result), stringResource(R.string.chat_host_tool_parameters))
    val ink = MaterialTheme.colorScheme.onSurface
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(ink.copy(alpha = 0.045f)).padding(horizontal = 12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            labels.forEachIndexed { index, label ->
                val isInput = index == 1
                if ((if (isInput) input else output).isBlank()) return@forEachIndexed
                val active = isInput == showInput
                val toggle = if (input.isBlank() || output.isBlank()) Modifier else Modifier.selectable(
                    selected = active, role = androidx.compose.ui.semantics.Role.Tab, onClick = { inputSelected = isInput }
                )
                Box(toggle.heightIn(min = 48.dp).drawBehind {
                    if (active) drawRect(ink, topLeft = androidx.compose.ui.geometry.Offset(0f, size.height - 2.dp.toPx()))
                }, contentAlignment = Alignment.Center) {
                    Text(label, style = MaterialTheme.typography.labelMedium,
                        color = if (active) ink else MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        androidx.compose.material3.HorizontalDivider(color = ink.copy(alpha = 0.10f))
        androidx.compose.runtime.key(showInput) {
            androidx.compose.foundation.text.selection.SelectionContainer {
                Text(if (onRead != null && content.length > 2000) content.take(2000) + "…" else content,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 180.dp).verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
                    style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace,
                    color = if (failed && !showInput) MaterialTheme.colorScheme.error else ink)
            }
        }
        if (onRead != null && content.length > 2000) {
            TextButton(onClick = { onRead(showInput, labels[if (showInput) 1 else 0], content) }) {
                Text(stringResource(R.string.canonical_reader_open))
            }
        }
    }
}

internal fun hostToolIcon(toolName: String): ImageVector {
    val normalized = toolName.trim().lowercase().replace(Regex("[\\s-]+"), "_")
    return when {
        normalized == "pty_screenshot" -> Icons.Filled.PhotoCamera
        normalized.startsWith("pty_") -> Icons.Filled.Terminal
        hostToolIsBrowserTool(toolName) || normalized.contains("search") || normalized.contains("web") -> Icons.Filled.Public
        normalized.contains("file") || normalized.contains("read") || normalized.contains("write") -> Icons.Filled.Description
        else -> Icons.Filled.Computer
    }
}

private val hostToolGlyphSize = 28.dp

@Composable
private fun HostToolStatusGlyph(
    icon: ImageVector,
    tint: Color,
    running: Boolean
) {
    val pulse = if (running) {
        val transition = rememberInfiniteTransition(label = "tool-status")
        val animatedPulse by transition.animateFloat(
            initialValue = 0.88f,
            targetValue = 1.12f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 1_300),
                repeatMode = RepeatMode.Reverse
            ),
            label = "tool-status-pulse"
        )
        animatedPulse
    } else {
        1f
    }
    Box(modifier = Modifier.size(hostToolGlyphSize), contentAlignment = Alignment.Center) {
        Box(
            modifier = Modifier
                .size(26.dp)
                .graphicsLayer {
                    scaleX = if (running) pulse else 1f
                    scaleY = if (running) pulse else 1f
                    alpha = if (running) 0.15f else 0.12f
                }
                .clip(CircleShape)
                .background(tint)
        )
        if (running) {
            CircularProgressIndicator(
                modifier = Modifier.size(16.dp),
                strokeWidth = 2.dp,
                color = tint,
                trackColor = tint.copy(alpha = 0.24f),
            )
        } else {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = tint
            )
        }
    }
}

@Composable
private fun HostToolDetailBlock(title: String, text: String) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp)
            .clip(RoundedCornerShape(NolaRadius.sm))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f))
            .padding(horizontal = 10.dp, vertical = 8.dp)
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = FontFamily.Monospace,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
}

private fun hostToolFileSummary(argsPreview: String): String {
    if (argsPreview.isBlank()) return ""
    val patterns = listOf(
        Regex("(?im)(?:^|[,{\\s])path\\s*[:=]\\s*[\\\"']?([^,}\\n\\\"']+)"),
        Regex("(?im)\\\"path\\\"\\s*:\\s*\\\"([^\\\"]+)\\\"")
    )
    return patterns
        .flatMap { regex -> regex.findAll(argsPreview).map { it.groupValues[1].trim() }.toList() }
        .filter { it.isNotBlank() }
        .distinct()
        .take(8)
        .joinToString(separator = "\n")
}

private fun hostToolCarriesFilePayload(toolName: String, argsPreview: String): Boolean {
    if (hostToolFileSummary(argsPreview).isNotBlank()) return true
    val normalized = toolName.lowercase().replace('-', '_')
    return listOf(
        "read_file",
        "write_file",
        "edit_file",
        "apply_patch",
        "create_file",
        "delete_file",
        "move_file",
        "copy_file",
        "notebook",
        "document",
        "spreadsheet",
        "presentation",
    ).any(normalized::contains)
}

@Composable
private fun HostToolScreenshotPreview(
    screenshotUri: String,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier
) {
    var load by remember(screenshotUri) { mutableStateOf(HostToolScreenshotLoad()) }
    LaunchedEffect(screenshotUri) {
        load = HostToolScreenshotLoad()
        load = HostToolScreenshotLoad(
            loading = false,
            bitmap = loadHostToolScreenshot(screenshotUri)
        )
    }
    val bitmap = load.bitmap
    Box(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(max = 220.dp)
            .clip(RoundedCornerShape(NolaRadius.md))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .clickable(role = androidx.compose.ui.semantics.Role.Button, onClick = onOpen)
            .heightIn(min = 48.dp),
        contentAlignment = Alignment.Center
    ) {
        when {
            bitmap != null -> {
                Image(
                    bitmap = bitmap.asImageBitmap(),
                    contentDescription = stringResource(R.string.chat_host_tool_open_screenshot),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 220.dp),
                    contentScale = ContentScale.Fit
                )
            }
            load.loading -> {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp
                    )
                    Text(
                        text = stringResource(R.string.chat_host_tool_loading_screenshot),
                        style = MaterialTheme.typography.labelSmall
                    )
                }
            }
            else -> {
                Text(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    text = stringResource(R.string.chat_host_tool_open_screenshot),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary
                )
            }
        }
    }
}

private suspend fun loadHostToolScreenshot(uri: String): Bitmap? = withContext(Dispatchers.IO) {
    runCatching {
        val connection = (URL(uri).openConnection() as? HttpURLConnection) ?: return@runCatching null
        connection.connectTimeout = 5_000
        connection.readTimeout = 10_000
        connection.instanceFollowRedirects = false
        try {
            if (connection.responseCode !in 200..299) return@runCatching null
            val contentType = connection.contentType?.lowercase().orEmpty()
            if (contentType.isNotBlank() && !contentType.startsWith("image/")) return@runCatching null
            val output = ByteArrayOutputStream()
            connection.inputStream.use { input ->
                val buffer = ByteArray(8 * 1024)
                var total = 0
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    total += read
                    if (total > HOST_TOOL_SCREENSHOT_MAX_BYTES) return@runCatching null
                    output.write(buffer, 0, read)
                }
            }
            BitmapFactory.decodeByteArray(output.toByteArray(), 0, output.size())
        } finally {
            connection.disconnect()
        }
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
    permissionInstructions: List<com.nola.core.AgentPermissionInstruction> = emptyList(),
    taskAttribution: String? = null,
    pendingCount: Int = 1,
    modifier: Modifier = Modifier,
    allowEnabled: Boolean = true,
    reason: String? = null,
    commandPreview: String? = null,
    targetPreview: String? = null,
) {
    var instruction by remember(permissionIdentity) { mutableStateOf("") }
    var editingInstruction by remember(permissionIdentity) { mutableStateOf(false) }
    var showingDetails by remember(permissionIdentity) { mutableStateOf(false) }
    val validInstruction = runCatching { com.nola.core.normalizedPermissionInstruction(permissionIdentity, permissionInstructions, instruction) }.isSuccess
    val historyFull = permissionInstructions.size >= 16 || permissionInstructions.sumOf { it.permissionRequestId.toByteArray(Charsets.UTF_8).size.toLong() + it.instruction.toByteArray(Charsets.UTF_8).size } + permissionIdentity.toByteArray(Charsets.UTF_8).size >= 16384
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
        localizedReason.takeIf { it.isNotBlank() },
        previewText,
        commandPreview?.trim()?.takeIf { it.isNotEmpty() },
        message.trim().takeIf { it.isNotBlank() && it != rawReasonText && it != previewText && it != localizedReason },
    ).distinct().joinToString("\n\n")
    if (showingDetails) {
        NolaAlertDialog(
            onDismissRequest = { showingDetails = false },
            title = { Text(stringResource(R.string.permission_required_title, displayName)) },
            text = {
                Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
                    androidx.compose.foundation.text.selection.SelectionContainer { Text(detailsBody.ifBlank { message }) }
                    Spacer(Modifier.height(12.dp))
                    if (!taskAttribution.isNullOrBlank()) {
                        PermissionDetailRow(stringResource(R.string.chat_task_agent), taskAttribution)
                    }
                    PermissionDetailRow(stringResource(R.string.permission_detail_location), executionLocation)
                    PermissionDetailRow(stringResource(R.string.permission_detail_data), dataBoundary)
                    PermissionDetailRow(stringResource(R.string.permission_detail_validity), validity)
                }
            },
            confirmButton = {
                TextButton(onClick = { showingDetails = false }) { Text(stringResource(R.string.common_close)) }
            },
        )
    }
    val isHighRisk = AndroidPermissionReasonLocalizer.isHighRisk(toolName, message, rawReasonText)
    val accentColor = if (isHighRisk) MaterialTheme.colorScheme.error else NolaColors.warning
    Card(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 10.dp),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surface
        ),
        border = androidx.compose.foundation.BorderStroke(1.dp, accentColor.copy(alpha = 0.32f)),
        shape = RoundedCornerShape(NolaRadius.card)
    ) {
        Column(modifier = Modifier.padding(14.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                androidx.compose.material3.Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = accentColor.copy(alpha = 0.12f),
                    modifier = Modifier.size(28.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            Icons.Filled.Warning,
                            contentDescription = null,
                            tint = accentColor,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                Text(
                    text = stringResource(R.string.permission_required_title, displayName),
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (isHighRisk) {
                    androidx.compose.material3.Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = MaterialTheme.colorScheme.error.copy(alpha = 0.14f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f)),
                    ) {
                        Text(
                            text = stringResource(R.string.permission_high_risk_badge),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
                if (pendingCount > 1) {
                    androidx.compose.material3.Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant,
                    ) {
                        Text(
                            text = stringResource(R.string.permission_queue_pending, pendingCount),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            if (!taskAttribution.isNullOrBlank()) {
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = stringResource(R.string.permission_from_subagent, taskAttribution),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (localizedReason.isNotBlank()) {
                Spacer(modifier = Modifier.height(8.dp))
                Text(
                    text = localizedReason,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
            if (!previewText.isNullOrBlank()) {
                Spacer(modifier = Modifier.height(8.dp))
                androidx.compose.material3.Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.16f)),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(max = 132.dp)
                                .verticalScroll(rememberScrollState())
                                .padding(vertical = 2.dp),
                        ) {
                            androidx.compose.foundation.text.selection.SelectionContainer {
                                Text(
                                    text = previewText,
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                            }
                        }
                        IconButton(
                            onClick = {
                                val clipboard = context.getSystemService(ClipboardManager::class.java)
                                if (clipboard != null) {
                                    clipboard.setPrimaryClip(ClipData.newPlainText(displayName, previewText))
                                    Toast.makeText(
                                        context,
                                        context.getString(R.string.permission_preview_copied),
                                        Toast.LENGTH_SHORT,
                                    ).show()
                                }
                            },
                            modifier = Modifier.size(32.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Filled.ContentCopy,
                                contentDescription = stringResource(R.string.chat_message_action_copy),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }
            }
            Spacer(modifier = Modifier.height(6.dp))
            Text(
                stringResource(R.string.permission_detail_location) + ": " + executionLocation,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            @OptIn(ExperimentalLayoutApi::class)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                TextButton(onClick = { showingDetails = true }, modifier = Modifier.testTag("permission.details.$permissionIdentity")) {
                    Text(stringResource(R.string.canonical_details))
                }
                if (onProvideInstruction != null) {
                    TextButton(onClick = { editingInstruction = !editingInstruction }, enabled = !historyFull) {
                        Text(stringResource(R.string.permission_add_instruction))
                    }
                }
            }
            if (!allowEnabled) Text(stringResource(R.string.permission_review_unavailable), style = MaterialTheme.typography.bodySmall)
            if (onProvideInstruction != null) {
                if (historyFull) Text(stringResource(R.string.permission_instruction_history_full))
                if (editingInstruction) {
                    androidx.compose.material3.OutlinedTextField(
                        value = instruction,
                        onValueChange = { instruction = it },
                        label = { Text(stringResource(R.string.permission_instruction_label)) },
                        supportingText = { Text(stringResource(if (historyFull) R.string.permission_instruction_history_full else R.string.permission_instruction_limit)) },
                        isError = instruction.trim().toByteArray(Charsets.UTF_8).size > 4096,
                        modifier = Modifier.fillMaxWidth(),
                        maxLines = 6,
                    )
                    TextButton(onClick = { onProvideInstruction(instruction.trim()) }, enabled = validInstruction) {
                        Text(stringResource(R.string.permission_send_instruction))
                    }
                }
            }
            Spacer(modifier = Modifier.height(10.dp))
            val configuration = LocalConfiguration.current
            val stackPrimaryButtons = configuration.screenWidthDp < 500 || configuration.fontScale > 1.2f
            val optionShape = NolaDialogTokens.optionShape
            val allowOnceInteraction = remember { MutableInteractionSource() }
            val allowAlwaysInteraction = remember { MutableInteractionSource() }
            val allowConversationInteraction = remember { MutableInteractionSource() }
            val denyInteraction = remember { MutableInteractionSource() }
            val hasConversationAllow = conversationAllowLabel != null && onAllowConversation != null
            val hasAlwaysAllow = alwaysAllowLabel != null && onAllowAlways != null
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Button(
                    onClick = {
                        haptics.primaryAction()
                        onAllow()
                    },
                    enabled = allowEnabled,
                    interactionSource = allowOnceInteraction,
                    shape = NolaDialogTokens.buttonShape,
                    colors = nolaPrimaryButtonColors(),
                    border = nolaPrimaryButtonBorder(enabled = allowEnabled),
                    elevation = nolaFlatButtonElevation(),
                    modifier = Modifier
                        .fillMaxWidth()
                        .nolaTactilePress(
                            interactionSource = allowOnceInteraction,
                            pressedScale = NolaMotion.tactileRowScale,
                        )
                        .heightIn(min = 44.dp)
                        .testTag("permission.allow-once.$permissionIdentity")
                ) {
                    Text(allowLabel, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (hasConversationAllow && hasAlwaysAllow && !stackPrimaryButtons) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = {
                                haptics.success()
                                onAllowConversation()
                            },
                            enabled = allowEnabled,
                            interactionSource = allowConversationInteraction,
                            shape = optionShape,
                            colors = nolaOptionButtonColors(),
                            border = nolaOptionButtonBorder(),
                            elevation = nolaFlatButtonElevation(),
                            modifier = Modifier
                                .weight(1f)
                                .nolaTactilePress(
                                    interactionSource = allowConversationInteraction,
                                    pressedScale = NolaMotion.tactileRowScale,
                                )
                                .heightIn(min = 42.dp)
                        ) {
                            Text(conversationAllowLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        Button(
                            onClick = {
                                haptics.success()
                                onAllowAlways()
                            },
                            enabled = allowEnabled,
                            interactionSource = allowAlwaysInteraction,
                            shape = optionShape,
                            colors = nolaOptionButtonColors(),
                            border = nolaOptionButtonBorder(),
                            elevation = nolaFlatButtonElevation(),
                            modifier = Modifier
                                .weight(1f)
                                .nolaTactilePress(
                                    interactionSource = allowAlwaysInteraction,
                                    pressedScale = NolaMotion.tactileRowScale,
                                )
                                .heightIn(min = 42.dp)
                                .testTag("permission.allow-always.$permissionIdentity")
                        ) {
                            Text(alwaysAllowLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    Button(
                        onClick = {
                            haptics.warning()
                            onDeny()
                        },
                        interactionSource = denyInteraction,
                        shape = optionShape,
                        colors = nolaDestructiveButtonColors(),
                        border = nolaDestructiveButtonBorder(),
                        elevation = nolaFlatButtonElevation(),
                        modifier = Modifier
                            .fillMaxWidth()
                            .nolaTactilePress(
                                interactionSource = denyInteraction,
                                pressedScale = NolaMotion.tactileRowScale,
                            )
                            .heightIn(min = 42.dp)
                    ) {
                        Text(stringResource(R.string.common_deny), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                } else {
                    if (hasAlwaysAllow) {
                        Button(
                            onClick = {
                                haptics.success()
                                onAllowAlways()
                            },
                            enabled = allowEnabled,
                            interactionSource = allowAlwaysInteraction,
                            shape = optionShape,
                            colors = nolaOptionButtonColors(),
                            border = nolaOptionButtonBorder(),
                            elevation = nolaFlatButtonElevation(),
                            modifier = Modifier
                                .fillMaxWidth()
                                .nolaTactilePress(
                                    interactionSource = allowAlwaysInteraction,
                                    pressedScale = NolaMotion.tactileRowScale,
                                )
                                .heightIn(min = 42.dp)
                                .testTag("permission.allow-always.$permissionIdentity")
                        ) {
                            Text(alwaysAllowLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (hasConversationAllow && !stackPrimaryButtons) {
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                onClick = {
                                    haptics.success()
                                    onAllowConversation()
                                },
                                enabled = allowEnabled,
                                interactionSource = allowConversationInteraction,
                                shape = optionShape,
                                colors = nolaOptionButtonColors(),
                                border = nolaOptionButtonBorder(),
                                elevation = nolaFlatButtonElevation(),
                                modifier = Modifier
                                    .weight(1f)
                                    .nolaTactilePress(
                                        interactionSource = allowConversationInteraction,
                                        pressedScale = NolaMotion.tactileRowScale,
                                    )
                                    .heightIn(min = 42.dp)
                            ) {
                                Text(conversationAllowLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            Button(
                                onClick = {
                                    haptics.warning()
                                    onDeny()
                                },
                                interactionSource = denyInteraction,
                                shape = optionShape,
                                colors = nolaDestructiveButtonColors(),
                                border = nolaDestructiveButtonBorder(),
                                elevation = nolaFlatButtonElevation(),
                                modifier = Modifier
                                    .weight(1f)
                                    .nolaTactilePress(
                                        interactionSource = denyInteraction,
                                        pressedScale = NolaMotion.tactileRowScale,
                                    )
                                    .heightIn(min = 42.dp)
                            ) {
                                Text(stringResource(R.string.common_deny), maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    } else {
                        if (hasConversationAllow) {
                            Button(
                                onClick = {
                                    haptics.success()
                                    onAllowConversation()
                                },
                                enabled = allowEnabled,
                                interactionSource = allowConversationInteraction,
                                shape = optionShape,
                                colors = nolaOptionButtonColors(),
                                border = nolaOptionButtonBorder(),
                                elevation = nolaFlatButtonElevation(),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .nolaTactilePress(
                                        interactionSource = allowConversationInteraction,
                                        pressedScale = NolaMotion.tactileRowScale,
                                    )
                                    .heightIn(min = 42.dp)
                            ) {
                                Text(conversationAllowLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        Button(
                            onClick = {
                                haptics.warning()
                                onDeny()
                            },
                            interactionSource = denyInteraction,
                            shape = optionShape,
                            colors = nolaDestructiveButtonColors(),
                            border = nolaDestructiveButtonBorder(),
                            elevation = nolaFlatButtonElevation(),
                            modifier = Modifier
                                .fillMaxWidth()
                                .nolaTactilePress(
                                    interactionSource = denyInteraction,
                                    pressedScale = NolaMotion.tactileRowScale,
                                )
                                .heightIn(min = 42.dp)
                        ) {
                            Text(stringResource(R.string.common_deny), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun NolaSwitch(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val haptics = rememberNolaHaptics()
    val isDark = NolaColors.isDark
    Switch(
        checked = checked,
        onCheckedChange = onCheckedChange?.let { callback ->
            { next ->
                haptics.selection()
                callback(next)
            }
        },
        modifier = modifier,
        enabled = enabled,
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
fun NolaDisclosureBar(
    title: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    subtitle: String? = null,
) {
    val haptics = rememberNolaHaptics()
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp))
            .clickable(
                enabled = enabled,
                role = androidx.compose.ui.semantics.Role.Button,
                onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand),
                onClick = {
                    haptics.selection()
                    onToggle()
                },
            )
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        NolaDisclosureChevron(expanded = expanded)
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
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(10.dp))
            .clickable(
                enabled = enabled,
                role = androidx.compose.ui.semantics.Role.DropdownList,
                onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand),
                onClick = onClick,
            )
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (!label.isNullOrBlank()) {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            text = value,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        NolaDisclosureChevron(expanded = expanded)
    }
}

@Composable
private fun PermissionDetailRow(label: String, value: String) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            value,
            style = MaterialTheme.typography.bodySmall,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurface
        )
    }
}
