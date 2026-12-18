package com.nola.ui.screen.chat

import android.content.Context
import com.nola.R
import java.util.Locale

// Core-converged CLI-style slash commands shared across composer and Rust Core.
internal enum class ComposerCommand(
    val label: Int?,
    val acceptsArgument: Boolean = false,
    val executeInCore: Boolean = false,
) {
    help(R.string.composer_commands),
    status(null, false, true),
    new(null, false, true),
    clear(null, false, true),
    compact(R.string.composer_command_compact, false, true),
    `continue`(null, true, true),
    history(null, true, true),
    config(null, false, true),
    search(R.string.common_search, true),
    model(R.string.tab_models, true),
    thinking(null, true, true),
    allow(null, true, true),
    permissions(R.string.chat_permission_mode),
    plan(R.string.workspace_plans, true),
    stop(R.string.chat_stop),
    now(null, true, true),
    guide(null, true, true),
    tasks(null, false, true),
    jobs(null, false, true),
    experts(R.string.chat_experts),
    agent(null, true, true),
    rooms(null, false, true),
    goal(R.string.composer_command_goal, true),
    goals(null, false, true),
    resources(R.string.inspector_resources),
    sources(null, false, true),
    mcp(null, false, true),
    memory(null, true, true),
    skills(null, false, true),
    tools(null, true, true),
    diff(null, true, true),
    checkpoints(null, false, true);

    fun runsInCore(argument: String): Boolean {
        if (executeInCore) return true
        val trimmed = argument.trim()
        return trimmed.isNotEmpty() && (this == model || this == plan)
    }

    fun displayLabel(context: Context): String {
        if (label != null) return context.getString(label)
        val isZh = Locale.getDefault().language.startsWith("zh")
        return when (this) {
            status -> if (isZh) "查看会话、模型与权限状态" else "Show session, model & permission status"
            new -> if (isZh) "开启新会话" else "Start a fresh conversation"
            clear -> if (isZh) "清空并开启新会话" else "Clear and start a new conversation"
            `continue` -> if (isZh) "继续当前会话" else "Continue the current session"
            history -> if (isZh) "查看会话事件历史" else "Inspect session event history"
            config -> if (isZh) "查看当前配置与工作区" else "Inspect active config & workspace"
            thinking -> if (isZh) "设置推理思考强度" else "Set reasoning effort (auto/low/medium/high)"
            allow -> if (isZh) "切换权限模式" else "Switch permission mode"
            now -> if (isZh) "中断当前回复并立即处理" else "Interrupt turn & process immediately"
            guide -> if (isZh) "运行中实时注入引导指令" else "Inject live steering guidance"
            tasks -> if (isZh) "查看后台子智能体任务" else "Inspect background tasks"
            jobs -> if (isZh) "查看后台任务" else "Inspect background jobs"
            agent -> if (isZh) "切换或清除专家角色" else "Select or clear active expert"
            rooms -> if (isZh) "列出协作房间" else "List AgentRooms"
            goals -> if (isZh) "列出自主目标" else "List autonomous goals"
            sources -> if (isZh) "列出 RAG 数据源" else "List RAG data sources"
            mcp -> if (isZh) "查看 MCP 服务状态" else "Inspect MCP servers"
            memory -> if (isZh) "查看或检索长期记忆" else "List or search persistent memory"
            skills -> if (isZh) "查看可用技能列表" else "List available skills"
            tools -> if (isZh) "查看已注册工具" else "Inspect registered tools"
            diff -> if (isZh) "查看 Git 状态与差异" else "Show Git status and diff"
            checkpoints -> if (isZh) "列出工作区检查点" else "List workspace checkpoints"
            else -> name
        }
    }

    companion object {
        fun query(text: String): String? =
            text.takeIf { it.startsWith('/') && !it.startsWith("//") && it.drop(1).none { char -> char.isWhitespace() || char == '/' } }
                ?.drop(1)?.lowercase()

        fun parse(text: String): Pair<ComposerCommand?, String>? {
            if (!text.startsWith('/') || text.startsWith("//")) return null
            val parts = text.drop(1).trim().split(Regex("\\s+"))
            val command = entries.find { it.name == parts.first().lowercase() }
            val argument = parts.drop(1).joinToString(" ")
            return Pair(command?.takeIf { it.acceptsArgument || argument.isEmpty() }, argument)
        }
    }
}
