// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.dto

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.net.URI

internal data class WorkerTarget(
    val os: String = "windows",
    val modelSource: String = "host",
    val capability: String = "default",
    val name: String = "",
) {
    fun resolved(existing: List<WorkerAccess>, pending: WorkerInvitation?): WorkerTarget {
        if (name.isNotBlank()) return copy(name = name.trim())
        if (pending?.target?.os == os) return copy(name = pending.target.name)
        val used = existing.mapTo(hashSetOf()) { it.name }
        var index = 1
        while ("$os-$index" in used) index++
        return copy(name = "$os-$index")
    }
}

@Serializable
internal data class WorkerAccess(
    @SerialName("token_id") val id: String,
    @SerialName("node_id") val name: String,
    val os: String,
    val source: String,
    val bound: Boolean,
) {
    fun valid() = id.matches(Regex("[A-Za-z0-9_-]{1,128}")) && name.isNotBlank() && source in sources
}

private val sources = setOf("host", "worker", "delegated")

@Serializable
internal data class WorkerAccessList(val ok: Boolean, val pairings: List<WorkerAccess>)

@Serializable
internal class WorkerAccessReceipt(val ok: Boolean)

// Avoid generated toString(), persistence and saved instance state for one-use codes.
internal class WorkerInvitation(
    val access: WorkerAccess,
    val target: WorkerTarget,
    val address: String,
    val code: String,
    val fingerprint: String,
    val deadline: Long,
    val localOnly: Boolean = false,
    val workerCommand: String = "nola worker --pair $address --model-source ${target.modelSource}",
) {
    val id: String get() = access.id
}

@Serializable
internal class WorkerIssue(
    val ok: Boolean,
    val record: Record,
    val tls: Listener,
    val code: String,
    @SerialName("expires_at_sec") val expiresAtSec: Long? = null,
    @SerialName("local_only") val localOnly: Boolean? = null,
    @SerialName("worker_command") val workerCommand: String? = null,
) {
    @Serializable
    class Record(
        @SerialName("token_id") val id: String,
        @SerialName("node_id") val name: String,
        val os: String,
        @SerialName("secure_source") val source: String,
        @SerialName("allowed_caps") val caps: List<String>,
    )

    @Serializable
    class Listener(val host: String? = null, val port: Int, val fingerprint: String)

    fun invitation(origin: String, target: WorkerTarget, fallbackDeadline: Long): WorkerInvitation {
        val deadline = expiresAtSec?.takeIf { it > 0 }?.times(1000L) ?: fallbackDeadline
        check(ok && record.id.isNotEmpty() && target.name == record.name && target.modelSource == record.source)
        check(record.os == target.os && record.caps == listOf(target.capability))
        check(code.matches(Regex("[0-9]{8}")) && tls.fingerprint.matches(Regex("[0-9a-fA-F]{64}")))
        val host = (tls.host ?: URI(origin).host ?: error("host")).removeSurrounding("[", "]")
        val ip = if (host == "localhost") "127.0.0.1" else host
        // The CLI accepts numeric socket addresses only. Do not interpolate an
        // arbitrary host string into a command that will be pasted in a shell.
        check(tls.port in 1..65535)
        val address = if (':' in ip) {
            check(ip.matches(Regex("[0-9a-fA-F:.]{2,45}")) && URI("https://[$ip]").host != null)
            "[$ip]:" + tls.port
        } else {
            val octets = ip.split('.')
            check(octets.size == 4 && octets.all { it.matches(Regex("[0-9]{1,3}")) && it.toInt() in 0..255 })
            "$ip:" + tls.port
        }
        val isLocalOnly = (localOnly == true) || address.startsWith("127.") || address.startsWith("[::1]:") ||
            address.startsWith("0.0.0.0:") || address.startsWith("[::]:")
        val command = workerCommand?.takeIf { it.isNotBlank() }
            ?: "nola worker --pair $address --model-source ${target.modelSource}"
        val pending = WorkerAccess(record.id, record.name, record.os, record.source, bound = false)
        check(pending.valid() && deadline > System.currentTimeMillis())
        return WorkerInvitation(pending, target, address, code, tls.fingerprint, deadline, isLocalOnly, command)
    }
}
