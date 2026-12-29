package com.nola.ui.screen.chat

import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import com.nola.R
import com.nola.data.local.CorePresentationPolicy
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.projection.ConversationProjectionV1.ActivityState
import com.nola.domain.projection.ConversationProjectionV1.Part
import com.nola.ui.components.BuiltinToolNames
import com.nola.ui.components.NolaReplyMotion
import com.nola.ui.components.ReplyActivityLabel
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

private fun JsonObject.commandFields(): JsonObject? {
    if (this["sensitive"] == JsonPrimitive(true)) return null
    val fields = when (this["protocol_version"]) {
        null -> this
        JsonPrimitive(1) -> if (size == 2) this["value"] as? JsonObject ?: return null else return null
        else -> return null
    }
    if (fields["sensitive"] == JsonPrimitive(true)) return null
    if (("command" in fields) == ("cmd" in fields)) return null
    return fields
}

private fun JsonObject.commandText(): String? = commandFields()?.let { it.stringArgument("command") ?: it.stringArgument("cmd") }

internal data class CommandReview(val command: String, val description: String?, val options: String?)

/** Only parse the Host's actual review payload, never an unrevealed argument source. */
internal fun reviewedCommand(tool: String, review: String?): CommandReview? {
    if (review == null || review.length > 32 * 1024 || !AndroidExecutionStage.isCommand(tool)) return null
    val input = runCatching { Json.parseToJsonElement(review.removePrefix("$tool ")) as? JsonObject }.getOrNull()
    val fields = input?.commandFields() ?: return null
    val command = fields.stringArgument("command") ?: fields.stringArgument("cmd") ?: return null
    val description = fields.stringArgument("description")
    val extra = fields.filterKeys { it != "command" && it != "cmd" && (it != "description" || description == null) }
    return CommandReview(command, description, extra.takeIf { it.isNotEmpty() }?.let { JsonObject(it).toString() })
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
internal fun canonicalToolLabel(
    calls: List<Part.Tool>, interaction: ActivityState?, live: Boolean,
): ReplyActivityLabel {
    val summary = remember(calls) { summarize(calls) { it.state } }
    val tool = summary.focus
    val command = remember(tool.input, tool.capabilityId, tool.executionStage) { tool.commandPreview() }
    return toolActivityLabel(summary, tool.toolCallId, tool.activityLabel(), command, interaction, live)
}

@Composable
internal fun hostToolLabel(
    events: List<HostAgentToolEvent>, interaction: ActivityState?, live: Boolean,
): ReplyActivityLabel {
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
    return toolActivityLabel(summary, tool.id, hostToolDisplayName(tool.toolName), command, interaction, live)
}

@Composable
private fun toolActivityLabel(
    summary: ToolActivitySummary<*>, id: String, toolLabel: String, command: String?,
    interaction: ActivityState?, live: Boolean,
): ReplyActivityLabel {
    val state = interaction ?: summary.state
    val waiting = (live || interaction != null) &&
        (state == ActivityState.WaitingForPermission || state == ActivityState.WaitingForInput)
    val active = live && state in ACTIVE_TOOL_STATES
    // Debounce the display string only. Prompts and terminal facts remain immediate.
    val candidate = command ?: toolLabel
    var visibleCaptionId by remember { mutableStateOf<String?>(null) }
    if (active || waiting) LaunchedEffect(id, waiting) {
        // The title in an approval is already visible when execution starts.
        if (!waiting && visibleCaptionId != id) delay(NolaReplyMotion.delayMs.toLong())
        visibleCaptionId = id
    }
    // A brief call does not replace the title, as on every other client.
    if (active && visibleCaptionId != id) return ReplyActivityLabel(stringResource(R.string.chat_thinking), active = true)
    val generic = stringResource(R.string.chat_tool_activity)
    val title = when {
        interaction != null && summary.total > 1 -> generic
        waiting || active -> candidate
        summary.total == 1 -> candidate
        else -> generic
    }
    val status = when {
        waiting -> stringResource(if (state == ActivityState.WaitingForPermission)
            R.string.canonical_waiting_permission else R.string.canonical_waiting_input)
        live && state == ActivityState.Running -> if (summary.running == 1) stringResource(R.string.canonical_running)
            else stringResource(R.string.chat_tool_activity_running_format, summary.running)
        live && state == ActivityState.Pending -> stringResource(R.string.canonical_pending)
        state == ActivityState.Cancelled -> stringResource(R.string.canonical_cancelled)
        state == ActivityState.Completed && summary.completed == summary.total -> if (summary.total == 1)
            stringResource(R.string.canonical_completed) else stringResource(R.string.chat_tool_activity_completed_format, summary.total)
        state == ActivityState.Sealed -> stringResource(R.string.canonical_sealed)
        state == null -> stringResource(R.string.chat_cache_unknown)
        else -> stringResource(R.string.chat_steps_count, summary.total)
    }
    val secondary = when {
        waiting && summary.running > (if (interaction == null) 0 else 1) -> stringResource(R.string.chat_tool_activity_running_format, summary.running)
        !active && summary.total > 1 && summary.cancelled -> stringResource(R.string.chat_steps_count, summary.total)
        active && summary.cancelled -> stringResource(R.string.canonical_cancelled)
        else -> null
    }
    // The question and its choices already identify the action. Keep the
    // pending state readable without prefixing it with "Ask the user".
    if (waiting && state == ActivityState.WaitingForInput && command == null) {
        return ReplyActivityLabel(status, secondary = secondary, attention = true)
    }
    return ReplyActivityLabel(title, status, secondary, active = active && !waiting, attention = waiting, command = title == command)
}
