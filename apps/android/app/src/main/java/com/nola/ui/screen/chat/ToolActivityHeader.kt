package com.nola.ui.screen.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.local.CorePresentationPolicy
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.projection.ConversationProjectionV1.ActivityState
import com.nola.domain.projection.ConversationProjectionV1.Part
import com.nola.ui.components.BuiltinToolNames
import com.nola.ui.components.NolaColors
import com.nola.ui.components.hostToolDisplayName
import com.nola.ui.components.hostToolStatusStringRes
import com.nola.util.hostToolContainsSensitiveData
import kotlinx.coroutines.delay
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// This is a projection of a single snapshot, never a second copy of the running calls.
private data class ToolActivitySummary<T>(
    val focus: T,
    val state: ActivityState?,
    val total: Int,
    val running: Int,
    val completed: Int,
    val cancelled: Boolean,
)

private inline fun <T> summarize(calls: List<T>, status: (T) -> ActivityState?): ToolActivitySummary<T> {
    var running = 0
    var completed = 0
    var cancelled = false
    var focus = calls.last()
    var priority = -1
    for (call in calls) {
        val rank = when (status(call)) {
            ActivityState.WaitingForPermission, ActivityState.WaitingForInput -> 5
            ActivityState.Running -> { running++; 4 }
            ActivityState.Pending -> 3
            ActivityState.Failed -> 1
            ActivityState.Cancelled -> { cancelled = true; 2 }
            ActivityState.Completed -> { completed++; 0 }
            else -> 0
        }
        if (rank >= priority) {
            focus = call
            priority = rank
        }
    }
    return ToolActivitySummary(focus, status(focus), calls.size, running, completed, cancelled)
}

private fun HostAgentToolEvent.activityState() = when (hostToolStatusStringRes(status, error)) {
    R.string.chat_host_tool_status_running -> ActivityState.Running
    R.string.canonical_pending -> ActivityState.Pending
    R.string.chat_host_tool_status_permission_required -> ActivityState.WaitingForPermission
    R.string.canonical_waiting_input -> ActivityState.WaitingForInput
    R.string.chat_host_tool_status_succeeded -> ActivityState.Completed
    R.string.chat_host_tool_status_failed -> ActivityState.Failed
    R.string.canonical_cancelled -> ActivityState.Cancelled
    R.string.canonical_sealed -> ActivityState.Sealed
    else -> null
}

private fun JsonObject?.stringArgument(key: String): String? =
    (this?.get(key) as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }

private fun JsonObject.commandText(): String? {
    if (this["sensitive"] == JsonPrimitive(true)) return null
    val fields = when (this["protocol_version"]) {
        null -> this
        JsonPrimitive(1) -> this["value"] as? JsonObject ?: return null
        else -> return null
    }
    if (fields["sensitive"] == JsonPrimitive(true)) return null
    return fields.stringArgument("command") ?: fields.stringArgument("cmd")
}

internal fun Part.Tool.commandText(): String? = (input as? JsonObject)?.commandText()

internal fun Part.Tool.commandPreview(): String? =
    commandText().commandPreview(capabilityId, executionStage)

// Core titles can be action descriptions in the host's language. Use the shared
// localized tool name and an explicit file argument rather than parsing that prose.
@Composable
internal fun Part.Tool.activityLabel(): String {
    val locale = LocalConfiguration.current.locales[0]
    val builtin = remember(capabilityId, locale) { BuiltinToolNames.label(capabilityId, null, locale) }
    if (builtin == null) {
        val safeTitle = remember(title, capabilityId, executionStage, input) {
            val fields = input as? JsonObject
            title.takeUnless {
                AndroidExecutionStage.isCommand(capabilityId, executionStage) ||
                    fields?.containsKey("command") == true || fields?.containsKey("cmd") == true ||
                    fields?.get("sensitive") == JsonPrimitive(true) || hostToolContainsSensitiveData(it)
            }
        }
        return hostToolDisplayName(capabilityId, safeTitle)
    }
    val filename = remember(input, capabilityId, executionStage) {
        val fields = input as? JsonObject
        if (AndroidExecutionStage.isCommand(capabilityId, executionStage) || fields?.get("sensitive") == JsonPrimitive(true)) return@remember null
        fields.stringArgument("path")
            ?.takeIf { it.length <= 4096 && !hostToolContainsSensitiveData(it) }
            ?.substringAfterLast('/')?.substringAfterLast('\\')
            ?.takeIf { it.isNotBlank() && it.length <= 128 && !it.any(Char::isISOControl) }
    }
    return if (filename == null) builtin else "$builtin · $filename"
}

// Only a known executable may reach a compact title. Paths, arguments and
// shell text stay in the disclosure and the original approval review.
internal fun String?.commandPreview(capabilityId: String, stage: String? = null): String? {
    if (this == null || length > 4096 || !AndroidExecutionStage.isCommand(capabilityId, stage) ||
        hostToolContainsSensitiveData(this)) return null
    val command = trim()
    val word = command.takeWhile { !it.isWhitespace() }
    val executable = word.substringAfterLast('/').substringAfterLast('\\')
    if (executable.any { it.code > 127 }) return null
    val program = executable.lowercase().removeSuffix(".exe")
    if (program !in CorePresentationPolicy.commandPreviewPrograms) return null
    return if (word.length == command.length) program else "$program …"
}

@Composable
internal fun CanonicalToolHeader(
    calls: List<Part.Tool>, expanded: Boolean, interaction: ActivityState?, onToggle: () -> Unit,
) {
    val summary = remember(calls) { summarize(calls) { it.state } }
    val tool = summary.focus
    val command = remember(tool.input, tool.capabilityId, tool.executionStage) { tool.commandPreview() }
    ToolActivityHeader(summary, tool.toolCallId, tool.activityLabel(), command, expanded, interaction, onToggle)
}

@Composable
internal fun HostToolHeader(events: List<HostAgentToolEvent>, expanded: Boolean, interaction: ActivityState?, onToggle: () -> Unit) {
    val summary = remember(events) { summarize(events) { it.activityState() } }
    val tool = summary.focus
    val command = remember(tool.toolName, tool.sensitive, tool.args, tool.argsPreview) {
        if (tool.sensitive || tool.args["sensitive"]?.toString() == "true") null else {
            val raw = if (tool.argsPreview.startsWith('{')) {
                tool.argsPreview.takeIf { it.length <= 16384 }?.let { encoded ->
                    runCatching { (Json.parseToJsonElement(encoded) as? JsonObject)?.commandText() }.getOrNull()
                }
            } else (tool.args["command"] ?: tool.args["cmd"]) as? String
            raw.commandPreview(tool.toolName)
        }
    }
    ToolActivityHeader(summary, tool.id, hostToolDisplayName(tool.toolName), command, expanded, interaction, onToggle)
}

@Composable
private fun ToolActivityHeader(
    summary: ToolActivitySummary<*>, id: String, toolLabel: String, command: String?, expanded: Boolean,
    interaction: ActivityState?, onToggle: () -> Unit,
) {
    val state = interaction ?: summary.state
    val waiting = state == ActivityState.WaitingForPermission || state == ActivityState.WaitingForInput
    val active = state in ACTIVE_TOOL_STATES
    // The header is present on the first frame. Short calls do not flash a spinner
    // or a transient command. Approval and terminal states are always immediate.
    val running = state == ActivityState.Running
    var showProgress by remember(id, running) { mutableStateOf(false) }
    if (running) LaunchedEffect(id) { delay(180); showProgress = true }
    val preview = command?.takeIf { waiting || showProgress || !active && summary.total == 1 }
    val title = when {
        interaction != null && summary.total > 1 -> stringResource(R.string.chat_tool_activity)
        preview != null -> preview
        active || summary.total == 1 -> toolLabel
        else -> stringResource(R.string.chat_tool_activity)
    }
    val status = when (state) {
        ActivityState.WaitingForPermission -> stringResource(R.string.canonical_waiting_permission)
        ActivityState.WaitingForInput -> stringResource(R.string.canonical_waiting_input)
        ActivityState.Running -> if (summary.running == 1) stringResource(R.string.canonical_running)
            else stringResource(R.string.chat_tool_activity_running_format, summary.running)
        ActivityState.Pending -> stringResource(R.string.canonical_pending)
        ActivityState.Failed -> stringResource(R.string.chat_steps_count, summary.total)
        ActivityState.Cancelled -> stringResource(R.string.canonical_cancelled)
        ActivityState.Completed -> when {
            summary.total == 1 -> stringResource(R.string.canonical_completed)
            summary.completed == summary.total -> stringResource(R.string.chat_tool_activity_completed_format, summary.total)
            else -> stringResource(R.string.chat_steps_count, summary.total)
        }
        ActivityState.Sealed -> stringResource(R.string.canonical_sealed)
        null -> stringResource(R.string.chat_cache_unknown)
    }
    val secondary = when {
        waiting && summary.running > (if (interaction == null) 0 else 1) -> stringResource(R.string.chat_tool_activity_running_format, summary.running)
        !active && summary.total > 1 && summary.cancelled -> stringResource(R.string.chat_steps_count, summary.total)
        else -> null
    }
    val disclosure = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand)
    val ink = when {
        waiting -> NolaColors.warning
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.tool.activity")
            .semantics { stateDescription = status }.clickable(role = Role.Button, onClickLabel = disclosure, onClick = onToggle)
            .padding(horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        Box(Modifier.size(17.dp), contentAlignment = Alignment.Center) {
            when {
                showProgress && android.animation.ValueAnimator.areAnimatorsEnabled() ->
                    CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 1.6.dp)
                waiting -> Icon(Icons.Filled.Schedule, null, tint = ink)
                state == ActivityState.Cancelled -> Icon(Icons.Filled.Cancel, null, tint = ink)
                command != null -> Icon(Icons.Filled.Terminal, null, tint = ink)
                else -> Icon(Icons.Filled.Build, null, tint = ink)
            }
        }
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            fontFamily = if (preview != null) FontFamily.Monospace else null,
            color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (summary.cancelled && state != ActivityState.Cancelled) {
            Icon(Icons.Filled.Cancel, stringResource(R.string.canonical_cancelled), Modifier.size(15.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Column(Modifier.widthIn(max = 136.dp), horizontalAlignment = Alignment.End) {
            Text(status, style = MaterialTheme.typography.labelMedium, color = ink,
                maxLines = if (secondary == null) 2 else 1, overflow = TextOverflow.Ellipsis)
            if (secondary != null) Text(secondary, style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}
