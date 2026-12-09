// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.components

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import com.nola.R

/**
 * Pure Kotlin canonical Rust policy-reason matcher & localizer.
 *
 * Keeps JVM-testable pattern matching decoupled from Android [android.content.Context]
 * so all 10+ canonical Rust policy reasons are verified deterministically in unit tests
 * and never leak raw English policy strings in non-English locales.
 */
object AndroidPermissionReasonLocalizer {

    data class Match(
        val key: String,
        val arg: String? = null,
        val isToolArg: Boolean = false,
    )

    private const val PREFIX_CAUTIOUS_OVERWRITE =
        "cautious profile requires approval to overwrite existing file via "
    private const val PREFIX_CAUTIOUS_TOOL =
        "cautious profile requires approval for "
    private const val PREFIX_APPROVAL_REQUIRED =
        "approval required for "
    private const val PREFIX_WORKSPACE_AUTO =
        "workspace_auto profile requires approval for "
    private const val SUFFIX_OUTSIDE_WORKSPACE =
        " outside workspace"
    private const val PREFIX_MUTATING_MCP =
        "workspace_auto profile requires approval for mutating mcp tool "
    private const val PREFIX_NETWORK_TOOL =
        "workspace_auto profile requires approval for network tool "
    private const val PREFIX_DESTRUCTIVE_GIT =
        "workspace_auto profile requires approval for destructive git action '"
    private const val PREFIX_DANGEROUS_SHELL =
        "dangerous shell command ("
    private const val SUFFIX_DANGEROUS_SHELL =
        ") requires approval"
    private const val PREFIX_PROTECTED_METADATA =
        "modifying protected workspace metadata '"
    private const val SUFFIX_PROTECTED_METADATA =
        "' requires approval"

    fun match(rawReason: String, fallbackTool: String = ""): Match? {
        val raw = rawReason.trim()
        if (raw.isEmpty()) return null
        val lower = raw.lowercase()

        if (lower == "computer control requires approval" ||
            lower == "workspace_auto profile requires approval for desktop control via computer"
        ) {
            return Match(key = "policy_reason_computer_control")
        }
        if (lower == "workspace_auto profile requires approval for delete_file") {
            return Match(key = "policy_reason_delete_file")
        }
        if (lower.startsWith(PREFIX_CAUTIOUS_OVERWRITE)) {
            val tool = raw.substring(PREFIX_CAUTIOUS_OVERWRITE.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_cautious_overwrite", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_CAUTIOUS_TOOL)) {
            val tool = raw.substring(PREFIX_CAUTIOUS_TOOL.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_cautious_tool", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_APPROVAL_REQUIRED)) {
            val tool = raw.substring(PREFIX_APPROVAL_REQUIRED.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_cautious_tool", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_WORKSPACE_AUTO) && lower.endsWith(SUFFIX_OUTSIDE_WORKSPACE)) {
            val inner = raw.substring(
                PREFIX_WORKSPACE_AUTO.length,
                raw.length - SUFFIX_OUTSIDE_WORKSPACE.length,
            ).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_outside_workspace", arg = inner, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_MUTATING_MCP)) {
            val tool = raw.substring(PREFIX_MUTATING_MCP.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_mutating_mcp", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_NETWORK_TOOL)) {
            val tool = raw.substring(PREFIX_NETWORK_TOOL.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_network_tool", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_DESTRUCTIVE_GIT) && raw.endsWith("'") && raw.length > PREFIX_DESTRUCTIVE_GIT.length + 1) {
            val action = raw.substring(PREFIX_DESTRUCTIVE_GIT.length, raw.length - 1).trim()
            return Match(key = "policy_reason_destructive_git", arg = action, isToolArg = false)
        }
        if (lower.startsWith(PREFIX_WORKSPACE_AUTO)) {
            val tool = raw.substring(PREFIX_WORKSPACE_AUTO.length).trim().ifEmpty { fallbackTool }
            return Match(key = "policy_reason_cautious_tool", arg = tool, isToolArg = true)
        }
        if (lower.startsWith(PREFIX_DANGEROUS_SHELL) && lower.endsWith(SUFFIX_DANGEROUS_SHELL) &&
            raw.length > PREFIX_DANGEROUS_SHELL.length + SUFFIX_DANGEROUS_SHELL.length
        ) {
            val detail = raw.substring(
                PREFIX_DANGEROUS_SHELL.length,
                raw.length - SUFFIX_DANGEROUS_SHELL.length,
            ).trim()
            return Match(key = "policy_reason_dangerous_shell", arg = detail, isToolArg = false)
        }
        if (lower.startsWith(PREFIX_PROTECTED_METADATA) && lower.endsWith(SUFFIX_PROTECTED_METADATA) &&
            raw.length > PREFIX_PROTECTED_METADATA.length + SUFFIX_PROTECTED_METADATA.length
        ) {
            val detail = raw.substring(
                PREFIX_PROTECTED_METADATA.length,
                raw.length - SUFFIX_PROTECTED_METADATA.length,
            ).trim()
            return Match(key = "policy_reason_protected_metadata", arg = detail, isToolArg = false)
        }
        return null
    }

    @StringRes
    fun stringResForKey(key: String): Int? = when (key) {
        "policy_reason_computer_control" -> R.string.policy_reason_computer_control
        "policy_reason_delete_file" -> R.string.policy_reason_delete_file
        "policy_reason_cautious_overwrite" -> R.string.policy_reason_cautious_overwrite
        "policy_reason_cautious_tool" -> R.string.policy_reason_cautious_tool
        "policy_reason_outside_workspace" -> R.string.policy_reason_outside_workspace
        "policy_reason_mutating_mcp" -> R.string.policy_reason_mutating_mcp
        "policy_reason_network_tool" -> R.string.policy_reason_network_tool
        "policy_reason_destructive_git" -> R.string.policy_reason_destructive_git
        "policy_reason_dangerous_shell" -> R.string.policy_reason_dangerous_shell
        "policy_reason_protected_metadata" -> R.string.policy_reason_protected_metadata
        else -> null
    }

    fun isHighRisk(toolName: String, message: String, rawReason: String = ""): Boolean {
        val combined = "$message\n$rawReason"
        return toolName.equals("delete_file", ignoreCase = true) ||
            toolName.equals("messaging_manage", ignoreCase = true) ||
            combined.contains(".env", ignoreCase = true) ||
            combined.contains("sensitive", ignoreCase = true) ||
            combined.contains("credential", ignoreCase = true) ||
            combined.contains("dangerous shell command", ignoreCase = true) ||
            combined.contains("destructive git action", ignoreCase = true) ||
            combined.contains("protected workspace metadata", ignoreCase = true) ||
            combined.contains("outside workspace", ignoreCase = true)
    }

    @Composable
    fun localize(
        rawReason: String,
        fallbackTool: String = "",
    ): String {
        val trimmed = rawReason.trim()
        if (trimmed.isEmpty()) return ""
        val matched = match(trimmed, fallbackTool) ?: return trimmed
        val resId = stringResForKey(matched.key) ?: return trimmed
        val arg = matched.arg
        if (arg == null) {
            return stringResource(resId)
        }
        val formattedArg = if (matched.isToolArg) {
            hostToolDisplayName(arg)
        } else {
            arg
        }
        return stringResource(resId, formattedArg)
    }
}
