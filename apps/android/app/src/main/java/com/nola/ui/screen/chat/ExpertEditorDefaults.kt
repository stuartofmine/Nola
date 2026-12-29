// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.domain.model.ExternalAgents
import kotlinx.serialization.json.*

/** Complete configure_agent payload, preserving preferences the editor did not change.
 * An explicit default removes the selected ID; it never invents a None value. */
internal fun expertExecutorBinding(backendID: String, model: com.nola.data.remote.dto.ExecutionBackendModelDto? = null): JsonObject =
    buildJsonObject {
        put("backend", ExternalAgents.find(backendID)?.id ?: backendID)
        model?.let {
            put("model", it.id)
            if (backendID == "codex") it.providerId?.let { provider -> put("model_provider", provider) }
        }
    }

internal val ANDROID_EXPERT_STANDARD_TOOLS: List<String> = listOf(
    "web_search",
    "web_fetch",
    "read_file",
    "write_file",
    "edit_file",
    "grep",
    "codebase_search",
    "git",
    "bash",
    "memory_search",
    "skill_load",
)

internal fun mergeExpertEditorDefaults(
    original: JsonObject,
    changeModel: Boolean,
    selectedModel: JsonObject?,
    changeTemplate: Boolean,
    selectedTemplateId: String?,
    reasoningEffort: String? = null,
    resetModelParameters: String? = null,
    changeExecutor: Boolean = false,
    executor: JsonObject? = null,
    changeSystemPrompt: Boolean = false,
    systemPrompt: String? = null,
    changeAllowedTools: Boolean = false,
    allowedTools: List<String>? = null,
    changeSubagentCallable: Boolean = false,
    subagentCallable: Boolean? = null,
    changeWorkspaceMode: Boolean = false,
    workspaceMode: String? = null,
    changeVerifyCmd: Boolean = false,
    verifyCmd: String? = null,
): JsonObject {
    if (!changeExecutor && !changeModel && !changeTemplate && reasoningEffort == null && resetModelParameters == null &&
        !changeSystemPrompt && !changeAllowedTools && !changeSubagentCallable && !changeWorkspaceMode && !changeVerifyCmd) return original
    val fields = original.toMutableMap()
    if (changeExecutor) {
        if (executor == null) fields.remove("expertExecutor") else fields["expertExecutor"] = executor
    }
    if (changeModel) {
        if (selectedModel == null) fields.remove("modelSelectionID") else {
            require(selectedModel.keys == setOf("modelSelectionID"))
            fields["modelSelectionID"] = selectedModel.getValue("modelSelectionID")
        }
    }
    if (resetModelParameters != null) {
        require(fields["modelSelectionID"] == JsonPrimitive(resetModelParameters))
        val overrides = (fields["modelOverrides"] as? JsonObject).orEmpty() - resetModelParameters
        if (overrides.isEmpty()) fields.remove("modelOverrides") else fields["modelOverrides"] = JsonObject(overrides)
    }
    if (changeTemplate) {
        if (selectedTemplateId == null) fields.remove("selectedPromptTemplateID")
        else { require(selectedTemplateId.isNotBlank()); fields["selectedPromptTemplateID"] = JsonPrimitive(selectedTemplateId) }
    }
    if (reasoningEffort != null) {
        require(reasoningEffort in listOf("automatic", "none", "minimal", "low", "medium", "high", "xhigh", "max"))
        if (reasoningEffort == "automatic") fields.remove("expertReasoningEffort")
        else fields["expertReasoningEffort"] = JsonPrimitive(reasoningEffort)
    }
    if (fields["expertExecutor"] is JsonObject) fields.remove("expertReasoningEffort")
    if (changeSystemPrompt) {
        val trimmed = systemPrompt?.trim().orEmpty()
        if (trimmed.isEmpty()) fields.remove("systemPrompt")
        else fields["systemPrompt"] = JsonPrimitive(systemPrompt!!)
    }
    if (changeAllowedTools) {
        val normalized = allowedTools.orEmpty().map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (normalized.isEmpty()) fields.remove("allowedTools")
        else fields["allowedTools"] = JsonArray(normalized.map(::JsonPrimitive))
    }
    if (changeSubagentCallable && subagentCallable != null) {
        fields["subagentCallable"] = JsonPrimitive(subagentCallable)
    }
    if (changeWorkspaceMode) {
        val mode = workspaceMode?.trim().orEmpty()
        if (mode == "worktree" || mode == "inherit") fields["defaultWorkspaceMode"] = JsonPrimitive(mode)
        else fields.remove("defaultWorkspaceMode")
    }
    if (changeVerifyCmd) {
        val cmd = verifyCmd?.trim().orEmpty()
        if (cmd.isEmpty()) fields.remove("defaultVerifyCmd")
        else fields["defaultVerifyCmd"] = JsonPrimitive(cmd)
    }
    return JsonObject(fields)
}
