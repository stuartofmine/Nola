// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.dto

import com.nola.core.TaskAssignment
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.util.UUID

@Serializable
internal data class VerifyNodes(
    val ok: Boolean,
    val host: Host,
    val nodes: List<Node>,
) {
    @Serializable
    data class Host(
        val os: String,
        val invoked: Boolean,
        @SerialName("active_runs") val activeRuns: Int,
        @SerialName("online_nodes") val onlineNodes: Int,
        @SerialName("total_nodes") val totalNodes: Int,
        val sharing: Boolean? = null,
        @SerialName("has_activity") val hasActivity: Boolean? = null,
        @SerialName("busy_nodes") val busyNodes: Int = 0,
    ) {
        val active: Boolean get() = hasActivity ?: (invoked || busyNodes > 0)
    }

    @Serializable
    data class Node(
        @SerialName("node_id") val id: String,
        val os: String,
        @SerialName("max_slots") val maxSlots: Int,
        @SerialName("busy_slots") val busySlots: Int,
        val online: Boolean,
        val invoked: Boolean,
        val capabilities: List<String> = emptyList(),
        @SerialName("task_scope") val taskScope: String? = null,
        @SerialName("model_source") val modelSource: String? = null,
    )
}

@Serializable
internal data class VerifyRuns(val ok: Boolean, val runs: List<VerifyRunSummary>)

@Serializable
internal data class VerifyRunSummary(
    val run: VerifyRun,
    val jobs: List<Job>,
    val approvals: List<VerifyApproval>,
) {
    val verifiedBranch: String?
        get() = approvals.firstOrNull {
            it.epoch == run.epoch && it.expectedOid == run.snapshotOid && it.action == VerifyDecision.APPROVE.name
        }?.verifiedRef

    @Serializable
    data class Job(
        @SerialName("job_id") val id: String,
        val epoch: Int,
        @SerialName("run_id") val runId: String? = null,
        @SerialName("target_cap") val targetCap: String? = null,
        @SerialName("touch_paths") val touchPaths: List<String>? = null,
        @SerialName("target_os") val targetOs: String,
        @SerialName("subtask_id") val subtaskId: String,
        val status: String,
        val command: String? = null,
        val goal: String? = null,
        val mode: String? = null,
        val access: String? = null,
        @SerialName("claimed_by_node_id") val claimedByNodeId: String? = null,
        val summary: String? = null,
        @SerialName("waiting_for_coordinator") val waitingForCoordinator: Boolean = false,
        @SerialName("verify_check_number") val verifyCheckNumber: Int? = null,
        val assignment: TaskAssignment? = null,
        @SerialName("model_source") val modelSource: String? = null,
    )
}

@Serializable
internal data class VerifyRun(
    @SerialName("run_id") val id: String,
    @SerialName("conversation_id") val conversationId: String,
    val epoch: Int,
    @SerialName("snapshot_oid") val snapshotOid: String,
    val phase: String,
    @SerialName("repo_root") val repoRoot: String? = null,
    @SerialName("sandbox_path") val sandboxPath: String? = null,
) {
    fun belongsTo(owner: String) = sameVerifyOwner(conversationId, owner)
}

internal fun sameVerifyOwner(id: String, owner: String): Boolean {
    if (owner == id) return owner.isNotBlank()
    if (owner.length != 36 || !id.equals(owner, ignoreCase = true)) return false
    return runCatching { UUID.fromString(owner).toString().equals(owner, ignoreCase = true) }.getOrDefault(false)
}

internal enum class VerifyDecision { APPROVE, REQUEST_CHANGES }

@Serializable
internal data class VerifyApproval(
    @SerialName("run_id") val runId: String,
    val epoch: Int,
    @SerialName("expected_oid") val expectedOid: String,
    val action: String,
    @SerialName("verified_ref") val verifiedRef: String? = null,
)

@Serializable
internal data class VerifyReceipt(val ok: Boolean, val run: VerifyRun, val approval: VerifyApproval)
