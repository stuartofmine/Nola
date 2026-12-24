package com.nola.ui.screen.chat

import com.nola.R
import com.nola.core.AgentCoreTaskHandle
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.data.local.CorePresentationPolicy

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
 * Semantic execution stage derived strictly from concrete tool capability IDs / part types
 * (never from user prompt text).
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

    fun liveNarrativeResId(): Int = when (this) {
        READING -> R.string.execution_stage_reading_live
        SEARCHING -> R.string.execution_stage_searching_live
        EDITING -> R.string.execution_stage_editing_live
        GIT -> R.string.execution_stage_git_live
        COMMAND -> R.string.execution_stage_command_live
        WEB -> R.string.execution_stage_web_live
        SKILL -> R.string.execution_stage_skill_live
        DESKTOP -> R.string.execution_stage_desktop_live
        MEMORY -> R.string.execution_stage_memory_live
        SAVING_MEMORY -> R.string.execution_stage_saving_memory_live
        DELEGATING -> R.string.execution_stage_delegating_live
        COMPACTING -> R.string.execution_stage_compacting_live
        ANALYZING -> R.string.chat_thinking
        WORKING -> R.string.execution_stage_working_live
    }

    fun doneSummaryResId(): Int = when (this) {
        READING -> R.string.execution_stage_reading_done
        SEARCHING -> R.string.execution_stage_searching_done
        EDITING -> R.string.execution_stage_editing_done
        GIT -> R.string.execution_stage_git_done
        COMMAND -> R.string.execution_stage_command_done
        WEB -> R.string.execution_stage_web_done
        SKILL -> R.string.execution_stage_skill_done
        DESKTOP -> R.string.execution_stage_desktop_done
        MEMORY -> R.string.execution_stage_memory_done
        SAVING_MEMORY -> R.string.execution_stage_saving_memory_done
        DELEGATING -> R.string.execution_stage_delegating_done
        COMPACTING -> R.string.execution_stage_compacting_done
        ANALYZING -> R.string.execution_stage_analyzing_done
        WORKING -> R.string.execution_stage_working_done
    }

    fun headerLabelResId(): Int = when (this) {
        READING -> R.string.execution_stage_reading_header
        SEARCHING -> R.string.execution_stage_searching_header
        EDITING -> R.string.execution_stage_editing_header
        GIT -> R.string.execution_stage_git_header
        COMMAND -> R.string.execution_stage_command_header
        WEB -> R.string.execution_stage_web_header
        SKILL -> R.string.execution_stage_skill_header
        DESKTOP -> R.string.execution_stage_desktop_header
        MEMORY -> R.string.execution_stage_memory_header
        SAVING_MEMORY -> R.string.execution_stage_saving_memory_header
        DELEGATING -> R.string.execution_stage_delegating_header
        COMPACTING -> R.string.execution_stage_compacting_header
        ANALYZING -> R.string.execution_stage_analyzing_header
        WORKING -> R.string.execution_stage_working_header
    }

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

        fun classifyTool(capabilityId: String?): AndroidExecutionStage {
            if (capabilityId.isNullOrBlank()) return WORKING
            val parts = capabilityId.trim().lowercase().split(separator)
            val rank = stageIndex[parts.joinToString("_")]
                ?: (if (parts.size > 2) stageIndex[parts.takeLast(2).joinToString("_")] else null)
                ?: parts.mapNotNull(stageIndex::get).minOrNull()
            return rank?.let(stages::get) ?: WORKING
        }

        fun classifyPart(part: ConversationProjectionV1.Part): AndroidExecutionStage = when (part) {
            is ConversationProjectionV1.Part.Reasoning -> ANALYZING
            is ConversationProjectionV1.Part.Compaction -> COMPACTING
            is ConversationProjectionV1.Part.Tool -> classifyTool(part.capabilityId)
            else -> WORKING
        }
    }
}

internal data class AndroidExecutionStageGroup(
    val stage: AndroidExecutionStage,
    val parts: List<ConversationProjectionV1.Part>,
)

/**
 * Groups consecutive same-stage activity parts while strictly preserving canonical order.
 */
internal fun groupActivityPartsByStage(
    parts: List<ConversationProjectionV1.Part>,
): List<AndroidExecutionStageGroup> {
    if (parts.isEmpty()) return emptyList()
    val groups = mutableListOf<AndroidExecutionStageGroup>()
    var currentStage: AndroidExecutionStage? = null
    var bucket = mutableListOf<ConversationProjectionV1.Part>()
    for (part in parts) {
        val stage = AndroidExecutionStage.classifyPart(part)
        if (stage == currentStage) {
            bucket.add(part)
        } else {
            if (currentStage != null && bucket.isNotEmpty()) {
                groups.add(AndroidExecutionStageGroup(currentStage, bucket.toList()))
            }
            currentStage = stage
            bucket = mutableListOf(part)
        }
    }
    if (currentStage != null && bucket.isNotEmpty()) {
        groups.add(AndroidExecutionStageGroup(currentStage, bucket.toList()))
    }
    return groups
}

internal val ACTIVE_TOOL_STATES = setOf(
    ConversationProjectionV1.ActivityState.Running,
    ConversationProjectionV1.ActivityState.Pending,
    ConversationProjectionV1.ActivityState.WaitingForPermission,
    ConversationProjectionV1.ActivityState.WaitingForInput,
)

/**
 * Determines the current live stage for the collapsed narrative banner.
 * During inter-tool gaps (no tool actively running, completed tools > 0), stays anchored on the
 * most recent concrete tool stage instead of flashing generic ANALYZING.
 */
internal fun activeExecutionStage(
    parts: List<ConversationProjectionV1.Part>,
    isLive: Boolean,
): AndroidExecutionStage {
    if (!isLive) {
        val lastTool = parts.lastOrNull {
            it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction
        }
        return if (lastTool != null) AndroidExecutionStage.classifyPart(lastTool) else AndroidExecutionStage.ANALYZING
    }
    val activeTool = parts.lastOrNull {
        it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES
    } as? ConversationProjectionV1.Part.Tool
    if (activeTool != null) {
        return AndroidExecutionStage.classifyTool(activeTool.capabilityId)
    }
    val lastConcreteTool = parts.lastOrNull {
        it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Compaction
    }
    if (lastConcreteTool != null) {
        return AndroidExecutionStage.classifyPart(lastConcreteTool)
    }
    return AndroidExecutionStage.ANALYZING
}

/**
 * Resolves the live collapsed narrative string resource ID.
 * When reply text has started streaming and no tool is actively running, shows "Drafting reply…".
 * Otherwise stays anchored on [activeExecutionStage].
 */
internal fun resolveLiveExecutionNarrativeResId(
    parts: List<ConversationProjectionV1.Part>,
    isLive: Boolean,
    hasStreamingText: Boolean = false,
): Int {
    if (isLive) {
        val hasActiveReasoning = parts.any {
            it is ConversationProjectionV1.Part.Reasoning && it.state in ACTIVE_TOOL_STATES
        }
        val hasActiveTool = parts.any {
            it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES
        }
        if (hasActiveReasoning && !hasActiveTool) {
            return R.string.chat_thinking
        }
        if (hasStreamingText && !hasActiveTool) {
            return R.string.execution_stage_drafting_reply_live
        }
    }
    return activeExecutionStage(parts, isLive).liveNarrativeResId()
}

/**
 * Summarizes completed tool execution counts by semantic stage (in order of first appearance),
 * always preserving [AndroidExecutionStage.COMPACTING] when present.
 */
internal fun summarizeCompletedStageCounts(
    parts: List<ConversationProjectionV1.Part>,
    maxStages: Int = 3,
): List<Pair<AndroidExecutionStage, Int>> {
    val counts = LinkedHashMap<AndroidExecutionStage, Int>()
    for (part in parts) {
        when (part) {
            is ConversationProjectionV1.Part.Tool -> {
                val stage = AndroidExecutionStage.classifyTool(part.capabilityId)
                counts[stage] = (counts[stage] ?: 0) + 1
            }
            is ConversationProjectionV1.Part.Compaction -> {
                counts[AndroidExecutionStage.COMPACTING] = (counts[AndroidExecutionStage.COMPACTING] ?: 0) + 1
            }
            else -> Unit
        }
    }
    val entries = counts.entries.map { it.key to it.value }
    if (entries.size <= maxStages) return entries
    val top = entries.take(maxStages).toMutableList()
    val compactingEntry = entries.firstOrNull { it.first == AndroidExecutionStage.COMPACTING }
    if (compactingEntry != null && top.none { it.first == AndroidExecutionStage.COMPACTING }) {
        if (top.isNotEmpty()) {
            top[top.lastIndex] = compactingEntry
        } else {
            top.add(compactingEntry)
        }
    }
    return top
}
