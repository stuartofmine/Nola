package com.nola.ui.screen.chat

import com.nola.R
import com.nola.core.AgentCoreTaskHandle
import com.nola.domain.projection.ConversationProjectionV1
import java.util.Locale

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
        MEMORY -> R.string.execution_stage_memory_header
        SAVING_MEMORY -> R.string.execution_stage_saving_memory_header
        DELEGATING -> R.string.execution_stage_delegating_header
        COMPACTING -> R.string.execution_stage_compacting_header
        ANALYZING -> R.string.execution_stage_analyzing_header
        WORKING -> R.string.execution_stage_working_header
    }

    companion object {
        private val READING_EXACT = setOf(
            "read_file", "view_file", "view_file_outline", "view_code_item",
            "list_dir", "list_directory", "workspace_list", "directory_list",
            "read_document", "inspect", "stat", "tree", "get_symbols",
            "read_skill_file", "files_read",
        )
        private val SEARCHING_EXACT = setOf(
            "find_by_name", "find_files", "glob", "grep", "grep_search",
            "ripgrep", "search_files", "search_code", "code_search",
        )
        private val EDITING_EXACT = setOf(
            "write_file", "write_to_file", "edit_file", "replace_file_content",
            "multi_replace_file_content", "apply_patch", "patch_file", "create_file",
            "delete_file", "move_file", "rename_file", "mkdir", "format_file",
            "insert_text", "modify_file", "files_write",
        )
        private val GIT_EXACT = setOf(
            "git", "git_status", "git_diff", "git_log", "git_commit",
            "git_branch", "git_checkout", "git_push", "git_pull",
            "git_merge", "git_rebase", "git_stash", "git_blame", "git_show",
        )
        private val COMMAND_EXACT = setOf(
            "bash", "shell", "run_command", "exec", "terminal", "pty",
            "pty_exec", "pty_write", "pty_screenshot", "pty_close",
            "command_status", "send_command_input", "run_script",
            "execute_code", "code_mode", "quickjs",
        )
        private val WEB_EXACT = setOf(
            "web_search", "search_web", "web_fetch", "fetch_url", "read_url",
            "open_url", "native_browser", "find_github_skill",
        )
        private val MEMORY_EXACT = setOf(
            "recall_memory", "save_memory", "search_memory", "update_memory",
            "delete_memory", "memory_search", "memory_write", "memory_read",
            "calendar", "contacts", "health", "clipboard", "location",
        )
        private val DELEGATING_EXACT = setOf(
            "subagent", "invoke_subagent", "delegate", "spawn_agent",
            "agent_room", "swarm", "workflow", "expert",
        )
        private val ANALYZING_EXACT = setOf(
            "plan", "think", "analyze", "reason", "evaluate", "summarize", "verify",
        )

        /**
         * Classifies a concrete tool capability ID (and optional fallback tool name/title)
         * into a calm semantic execution stage.
         */
        fun classifyTool(capabilityId: String?, title: String? = null): AndroidExecutionStage {
            val raw = capabilityId?.trim().takeUnless { it.isNullOrEmpty() }
                ?: title?.trim().orEmpty()
            if (raw.isEmpty()) return WORKING
            val lowerRaw = raw.lowercase(Locale.ROOT)
            if (lowerRaw == "context.compacted" || lowerRaw.contains("compact")) {
                return COMPACTING
            }
            val normalized = lowerRaw
                .replace('-', '_')
                .substringAfterLast('.')
                .substringAfterLast(':')
                .substringAfterLast('/')
                .trim()
            if (normalized.isEmpty()) return WORKING

            return when {
                normalized.contains("compact") -> COMPACTING

                normalized in WEB_EXACT ||
                    normalized.startsWith("web_") ||
                    normalized.startsWith("http_") ||
                    normalized.startsWith("browser_") ||
                    normalized.startsWith("cdp_") ||
                    normalized.startsWith("playwright_") -> WEB

                normalized == "memory_save" || normalized == "save_memory" -> SAVING_MEMORY
                normalized in MEMORY_EXACT ||
                    normalized.startsWith("memory_") ||
                    normalized.startsWith("knowledge_") ||
                    normalized.startsWith("wiki_") ||
                    normalized.startsWith("data_source") ||
                    normalized.startsWith("rag_") ||
                    normalized.startsWith("retrieve_") -> MEMORY

                normalized in GIT_EXACT ||
                    normalized.startsWith("git_") -> GIT

                normalized in SEARCHING_EXACT ||
                    normalized.startsWith("find_") ||
                    normalized.startsWith("grep_") ||
                    normalized.startsWith("glob_") ||
                    normalized.startsWith("search_") -> SEARCHING

                normalized in READING_EXACT ||
                    normalized.startsWith("read_") ||
                    normalized.startsWith("view_") ||
                    normalized.startsWith("list_") ||
                    normalized.startsWith("lsp_") -> READING

                normalized in EDITING_EXACT ||
                    normalized.startsWith("write_") ||
                    normalized.startsWith("edit_") ||
                    normalized.startsWith("patch_") ||
                    normalized.startsWith("delete_") ||
                    normalized.startsWith("create_") ||
                    normalized.startsWith("replace_") ||
                    normalized.startsWith("multi_replace") -> EDITING

                normalized in COMMAND_EXACT ||
                    normalized.startsWith("pty_") ||
                    normalized.startsWith("shell_") ||
                    normalized.startsWith("bash_") ||
                    normalized.startsWith("terminal_") ||
                    normalized.startsWith("exec_") -> COMMAND

                normalized in DELEGATING_EXACT ||
                    normalized.startsWith("subagent_") ||
                    normalized.startsWith("delegate_") ||
                    normalized.startsWith("expert_") ||
                    normalized.startsWith("task_") ||
                    normalized.startsWith("goal_") ||
                    normalized.startsWith("skill_") ||
                    normalized.startsWith("install_skill") -> DELEGATING

                normalized in ANALYZING_EXACT ||
                    normalized.startsWith("plan_") ||
                    normalized.startsWith("analyz") -> ANALYZING

                else -> WORKING
            }
        }

        fun classifyPart(part: ConversationProjectionV1.Part): AndroidExecutionStage = when (part) {
            is ConversationProjectionV1.Part.Reasoning -> ANALYZING
            is ConversationProjectionV1.Part.Compaction -> COMPACTING
            is ConversationProjectionV1.Part.Tool -> classifyTool(part.capabilityId, part.title)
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
        return AndroidExecutionStage.classifyTool(activeTool.capabilityId, activeTool.title)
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
internal fun resolveConcreteLiveHeading(
    parts: List<ConversationProjectionV1.Part>,
    isLive: Boolean,
    hasStreamingText: Boolean = false,
): String? {
    if (!isLive) return null
    fun concrete(raw: String?, capabilityId: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        val lower = trimmed.lowercase()
        val capLower = capabilityId?.trim()?.lowercase().orEmpty()
        if (lower == capLower || lower == "tool" || lower == "processing" || lower == "working" || lower == "running" || lower == "thinking") {
            return null
        }
        return trimmed
    }
    val activeTool = parts.lastOrNull {
        it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES
    } as? ConversationProjectionV1.Part.Tool
    if (activeTool != null) {
        return concrete(activeTool.title, activeTool.capabilityId)
    }
    if (hasStreamingText) return null
    val lastTool = parts.lastOrNull { it is ConversationProjectionV1.Part.Tool } as? ConversationProjectionV1.Part.Tool
    if (lastTool != null) {
        return concrete(lastTool.title, lastTool.capabilityId)
    }
    val reasoning = parts.lastOrNull { it is ConversationProjectionV1.Part.Reasoning } as? ConversationProjectionV1.Part.Reasoning
    if (reasoning != null) {
        return concrete(reasoning.title, "thinking")
    }
    return null
}

internal fun resolveLiveExecutionNarrativeResId(
    parts: List<ConversationProjectionV1.Part>,
    isLive: Boolean,
    hasStreamingText: Boolean = false,
): Int {
    if (isLive && hasStreamingText) {
        val hasActiveTool = parts.any {
            it is ConversationProjectionV1.Part.Tool && it.state in ACTIVE_TOOL_STATES
        }
        if (!hasActiveTool) {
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
                val stage = AndroidExecutionStage.classifyTool(part.capabilityId, part.title)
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
