package com.nola.core

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

data class AndroidAgentPermissionRequest(
    val allowConversation: Boolean,
    val requestId: String,
    val callId: String,
    val toolName: String,
    val capability: String,
    val rationale: String,
    val scope: String?,
    val permissionInstructions: List<AgentPermissionInstruction> = emptyList(),
    val allowsInstruction: Boolean = true,
    val originKind: String? = null,
    val targetPreview: String? = null,
    val questionOptions: List<String>? = null,
)

sealed interface AndroidAgentPermissionAction {
    val requestId: String

    data class Immediate(
        override val requestId: String,
        val allow: Boolean
    ) : AndroidAgentPermissionAction

    data class RuntimePermissions(
        override val requestId: String,
        val permissions: List<String>
    ) : AndroidAgentPermissionAction

    data class OpenDocument(
        override val requestId: String,
        val write: Boolean,
        val mimeTypes: List<String> = listOf("*/*")
    ) : AndroidAgentPermissionAction

    data class Unavailable(
        override val requestId: String,
        val reason: String
    ) : AndroidAgentPermissionAction
}

enum class AndroidAgentPermissionUserDecision(val wireValue: String) {
    AllowOnce("allow_once"),
    AllowConversation("allow_conversation"),
    Deny("deny"),
    ProvideInstruction("provide_instruction")
}

data class AndroidAgentPermissionDecision(
    val requestId: String,
    val decision: AndroidAgentPermissionUserDecision,
    val scopedUri: String? = null,
    val instruction: String? = null,
) {
    val isAllowed: Boolean
        get() = decision == AndroidAgentPermissionUserDecision.AllowOnce || decision == AndroidAgentPermissionUserDecision.AllowConversation

    fun withConversationScope(enabled: Boolean): AndroidAgentPermissionDecision = copy(
        decision = if (enabled && isAllowed) {
            AndroidAgentPermissionUserDecision.AllowConversation
        } else {
            decision
        }
    )
}

class AndroidAgentPermissionBroker(private val context: Context) {
    internal val inactiveApprovalMessage: String get() = context.getString(com.nola.R.string.chat_permission_inactive)

    /** Questions on the screen whose turn still waits. An answer to any other does nothing. */
    private val open = ConcurrentHashMap<String, AndroidAgentPermissionRequest>()

    fun bind(request: AndroidAgentPermissionRequest) { open[request.requestId] = request }
    fun clear(requestId: String) { open.remove(requestId) }

    internal fun isForeground(): Boolean {
        val processInfo = android.app.ActivityManager.RunningAppProcessInfo()
        android.app.ActivityManager.getMyMemoryState(processInfo)
        return processInfo.importance <=
            android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE
    }

    /** What Android itself must still be asked before this phone can do [toolName]. */
    fun missingPermissions(capability: String, toolName: String): List<String> = when (capability) {
        "location" -> listOf(Manifest.permission.ACCESS_COARSE_LOCATION)
        "calendar" -> listOfNotNull(Manifest.permission.READ_CALENDAR,
            Manifest.permission.WRITE_CALENDAR.takeIf { toolName != AndroidConversationDataTools.LEGACY_CALENDAR })
        else -> emptyList()
    }.filter { ContextCompat.checkSelfPermission(context, it) != PackageManager.PERMISSION_GRANTED }

    /** What follows the answer of the person: their choice of a file, or the question of Android itself. */
    fun actionFor(request: AndroidAgentPermissionRequest, userApproved: Boolean): AndroidAgentPermissionAction {
        val requestId = request.requestId
        if (open.remove(requestId) != request) return AndroidAgentPermissionAction.Unavailable(requestId, inactiveApprovalMessage)
        if (!userApproved) return AndroidAgentPermissionAction.Immediate(requestId, allow = false)
        if (request.capability == "files_read" || request.capability == "files_write") {
            return AndroidAgentPermissionAction.OpenDocument(requestId, write = request.capability == "files_write")
        }
        val missing = missingPermissions(request.capability, request.toolName)
        return if (missing.isEmpty()) AndroidAgentPermissionAction.Immediate(requestId, allow = true)
        else AndroidAgentPermissionAction.RuntimePermissions(requestId, missing)
    }

    fun runtimeResult(requestId: String, grants: Map<String, Boolean>): AndroidAgentPermissionDecision =
        AndroidAgentPermissionDecision(
            requestId = requestId,
            decision = if (grants.isNotEmpty() && grants.values.all { it }) {
                AndroidAgentPermissionUserDecision.AllowOnce
            } else {
                AndroidAgentPermissionUserDecision.Deny
            }
        )

    fun scopedResourceResult(
        requestId: String,
        uri: Uri?,
        write: Boolean,
        persistable: Boolean = false
    ): AndroidAgentPermissionDecision {
        if (uri == null) return AndroidAgentPermissionDecision(
            requestId,
            AndroidAgentPermissionUserDecision.Deny
        )
        if (persistable) {
            val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or
                (if (write) Intent.FLAG_GRANT_WRITE_URI_PERMISSION else 0)
            runCatching { context.contentResolver.takePersistableUriPermission(uri, flags) }
        }
        return AndroidAgentPermissionDecision(
            requestId = requestId,
            decision = AndroidAgentPermissionUserDecision.AllowOnce,
            scopedUri = uri.toString()
        )
    }
}
