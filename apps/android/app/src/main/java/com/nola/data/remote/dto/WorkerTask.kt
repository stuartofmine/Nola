// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@Serializable
internal data class HostConversationProject(
    val conversationId: String,
    @SerialName("workspace_root") val folder: String? = null,
)

/** The Host assigns one job per group. Recheck the complete pool, including
 * wildcard capabilities and the source of model credentials, before sending. */
internal data class VerifyDestination(val id: Id, val members: List<Member>) {
    data class Id(val os: String, val capability: String)
    data class Member(val name: String, val source: String?)

    companion object {
        fun options(nodes: VerifyNodes, forModel: Boolean): List<VerifyDestination> {
            val groups = mutableMapOf<Id, MutableSet<Member>>()
            val scope = if (forModel) "models" else "commands"
            for (node in nodes.nodes) {
                if (!node.online) continue
                val allowed = node.taskScope ?: if (node.os == "windows") "models" else "all"
                if (allowed != "all" && allowed != scope) continue
                val member = Member(node.id, if (forModel) node.modelSource else null)
                for (capability in node.capabilities) {
                    if (capability.isNotBlank()) groups.getOrPut(Id(node.os, capability)) { mutableSetOf() }.add(member)
                }
            }
            return groups.map { (id, pool) ->
                val members = pool + groups[Id(id.os, "*")].orEmpty()
                VerifyDestination(id, members.sortedBy { it.name })
            }.sortedWith(compareBy({ it.id.os }, { it.id.capability }))
        }
    }
}

internal class WorkerTaskIssue(val key: String) : IllegalStateException(key)

/** All draft input stays on this screen until the user reviews a frozen request.
 * Core owns assignment, snapshot creation, and all later state transitions. */
internal data class WorkerTask(
    val project: HostConversationProject,
    val group: VerifyDestination,
    val forModel: Boolean,
    val prompt: String,
    val files: List<String>,
) {
    private val subtask = "${group.id.os}-${group.id.capability}-1"
    private val mode = if (forModel) "agent_loop" else "deterministic_job"

    fun inputIssue(): String? = when {
        project.folder.isNullOrBlank() -> "requireGit"
        group.members.isEmpty() -> "noMatch"
        !forModel && (prompt.isBlank() || prompt == "true") -> "enterCommand"
        forModel && prompt.isBlank() -> "enterGoal"
        forModel && files.size !in 1..16 -> "pathLimit"
        forModel && files.any { file ->
            val path = file.replace('\\', '/')
            val parts = path.split('/')
            path.startsWith('/') || '\u0000' in path || path.getOrNull(1) == ':' ||
                ".." in parts || parts.none { it.isNotBlank() && it != "." }
        } -> "invalidPaths"
        else -> null
    }

    fun request(): JsonObject {
        inputIssue()?.let { throw WorkerTaskIssue(it) }
        val spec = buildJsonObject {
            put("subtask_id", subtask)
            put("target_os", group.id.os)
            put("target_cap", group.id.capability)
            put("mode", mode)
            put("access", "read_only")
            if (forModel) {
                put("goal", prompt)
                put("touch_paths", JsonArray(files.map { JsonPrimitive(it) }))
                put("max_steps", 1)
            } else {
                put("command", prompt)
            }
        }
        return buildJsonObject {
            put("conversation_id", project.conversationId)
            put("repo_root", checkNotNull(project.folder))
            put("specs", JsonArray(listOf(spec)))
        }
    }

    fun accepted(receipt: WorkerTaskReceipt): VerifyRunSummary {
        val run = receipt.run
        val job = receipt.jobs.single()
        check(receipt.ok && run.belongsTo(project.conversationId) && run.repoRoot == project.folder &&
            run.id.isNotBlank() && run.snapshotOid.isNotBlank() && job.id.isNotBlank() &&
            job.runId == run.id && job.epoch == run.epoch && job.subtaskId == subtask &&
            job.targetOs == group.id.os && job.targetCap == group.id.capability &&
            job.access == "read_only" && job.mode == mode)
        if (forModel) check(job.goal == prompt && job.touchPaths == files && job.command == null)
        else check(job.command == prompt)
        return VerifyRunSummary(run, receipt.jobs, emptyList())
    }
}

@Serializable
internal data class WorkerTaskReceipt(
    val ok: Boolean,
    val run: VerifyRun,
    val jobs: List<VerifyRunSummary.Job> = emptyList(),
)
