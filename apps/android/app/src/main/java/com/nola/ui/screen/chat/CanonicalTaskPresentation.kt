package com.nola.ui.screen.chat

import android.content.Context
import com.nola.R
import com.nola.ui.components.BuiltinToolNames
import com.nola.core.AgentCoreTaskHandle
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.data.local.CorePresentationPolicy

internal const val COMPACTION_STATUS = "context.compacted"

internal fun Context.compactionLabel(tokensBefore: String?, tokensAfter: String?, summary: String?): String {
    val before = tokensBefore?.toLongOrNull()?.takeIf { it >= 0 }
    val after = tokensAfter?.toLongOrNull()?.takeIf { it >= 0 }
    return when {
        before != null && after != null -> getString(R.string.chat_v2_context_compacted_range, before, after)
        after != null -> getString(R.string.chat_v2_context_compacted_after, after)
        !summary.isNullOrBlank() -> BuiltinToolNames.summary(COMPACTION_STATUS, summary, resources.configuration.locales[0])
        else -> getString(R.string.chat_v2_context_compacted)
    }
}

/** Task placement comes from the canonical publication, including after cold replay.
 * The task handle supplies current state; it cannot attach itself to another message. */
internal fun canonicalTaskHandles(
    coreSessionId: String?,
    parts: List<ConversationProjectionV1.Part>,
    handles: Map<String, AgentCoreTaskHandle>,
): List<AgentCoreTaskHandle> = parts.filterIsInstance<ConversationProjectionV1.Part.Task>()
    .mapNotNull { handles[it.taskId]?.takeIf { task -> task.ownerSessionId == coreSessionId } }
    .distinctBy { it.id }

/**
 * Prefer Core's execution stage, which also accounts for command arguments.
 * Older records fall back to the generated Core capability table.
 */
internal enum class AndroidExecutionStage {
    READING,
    SEARCHING,
    EDITING,
    GIT,
    COMMAND,
    WEB,
    SKILL,
    DESKTOP,
    MEMORY,
    SAVING_MEMORY,
    DELEGATING,
    COMPACTING,
    ANALYZING,
    WORKING;

    companion object {
        private val stages = CorePresentationPolicy.toolStages.map { row ->
            when (val name = row.substringBefore(' ')) {
                "savingMemory" -> SAVING_MEMORY
                "building", "testing", "inspectingDevice" -> COMMAND
                "toolLookup" -> SEARCHING
                else -> valueOf(name.uppercase())
            }
        }
        private val stageIndex = buildMap {
            CorePresentationPolicy.toolStages.forEachIndexed { rank, row ->
                row.lowercase().split(' ').forEach { put(it, rank) }
            }
        }
        private val separator = Regex("""[_.:/\s-]+""")

        private val canonicalStages = CorePresentationPolicy.toolStages.mapIndexed { index, row ->
            row.substringBefore(' ') to stages[index]
        }.toMap() + mapOf("working" to WORKING, "inspecting_device" to COMMAND)

        fun of(capabilityId: String, stage: String? = null): AndroidExecutionStage = canonicalStages[stage] ?: classifyTool(capabilityId)

        // Core can refine a shell call to Git without changing its actual capability.
        fun isCommand(capabilityId: String, stage: String? = null): Boolean =
            canonicalStages[stage] == COMMAND || classifyTool(capabilityId) == COMMAND

        private fun classifyTool(capabilityId: String?): AndroidExecutionStage {
            if (capabilityId.isNullOrBlank()) return WORKING
            val parts = capabilityId.trim().lowercase().split(separator)
            val rank = stageIndex[parts.joinToString("_")]
                ?: (if (parts.size > 2) stageIndex[parts.takeLast(2).joinToString("_")] else null)
                ?: parts.mapNotNull(stageIndex::get).minOrNull()
            return rank?.let(stages::get) ?: WORKING
        }
    }
}

internal val ACTIVE_TOOL_STATES = setOf(
    ConversationProjectionV1.ActivityState.Running,
    ConversationProjectionV1.ActivityState.Pending,
    ConversationProjectionV1.ActivityState.WaitingForPermission,
    ConversationProjectionV1.ActivityState.WaitingForInput,
)
