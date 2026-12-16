package com.nola.data.remote.api

import com.nola.core.NolaJson
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.decodeFromJsonElement

@Serializable
data class HostWorkspaceDirectoryEntry(
    val name: String = "",
    val path: String = "",
    @SerialName("is_root") val isRoot: Boolean = false,
)

@Serializable
data class HostWorkspaceDirectoryListing(
    val path: String = "",
    val parent: String? = null,
    val entries: List<HostWorkspaceDirectoryEntry> = emptyList(),
    @SerialName("shared_root_dirs") val sharedRootDirs: List<String> = emptyList(),
    @SerialName("default_workspace_dir") val defaultWorkspaceDir: String? = null,
    @SerialName("is_scratch_workspace") val isScratchWorkspace: Boolean = false,
    @SerialName("recent_workspaces") val recentWorkspaces: List<String> = emptyList(),
)

@Serializable
data class GitHubSkillSearchItem(
    val repo: String = "",
    val description: String? = null,
    val stars: Int = 0,
    val url: String = "",
    @SerialName("default_branch") val defaultBranch: String? = null,
    @SerialName("updated_at") val updatedAt: String? = null,
)

@Serializable
data class GitHubSkillInstallResult(
    val name: String = "",
    @SerialName("load_name") val loadName: String? = null,
    val description: String = "",
    val repo: String = "",
    val branch: String = "",
    @SerialName("skill_path") val skillPath: String = "",
    @SerialName("raw_url") val rawUrl: String = "",
    val path: String = "",
    @SerialName("base_directory") val baseDirectory: String = "",
    @SerialName("manifest_loaded") val manifestLoaded: Boolean = false,
)

private val workspaceListingJson = NolaJson.WireCoerced

fun parseHostWorkspaceDirectoryListing(raw: JsonObject): HostWorkspaceDirectoryListing =
    workspaceListingJson.decodeFromJsonElement(raw)

fun parseHostWorkspaceDirectoryListing(rawJson: String): HostWorkspaceDirectoryListing =
    workspaceListingJson.decodeFromString(rawJson)

fun parseGitHubSkillSearchResults(raw: JsonObject): List<GitHubSkillSearchItem> {
    val resultsArray = raw["results"] as? JsonArray ?: return emptyList()
    return resultsArray.mapNotNull { element ->
        runCatching { workspaceListingJson.decodeFromJsonElement<GitHubSkillSearchItem>(element) }.getOrNull()
    }.filter { it.repo.isNotBlank() }
}

fun parseGitHubSkillInstallResult(raw: JsonObject): GitHubSkillInstallResult {
    val installed = raw["installed"] as? JsonObject ?: raw
    return workspaceListingJson.decodeFromJsonElement(installed)
}

fun extractGitHubSkillErrorMessage(rawMessage: String?): String? {
    val text = rawMessage?.trim().orEmpty()
    if (text.isEmpty()) return null
    val jsonStart = text.indexOf('{')
    val jsonEnd = text.lastIndexOf('}')
    if (jsonStart in 0 until jsonEnd) {
        val obj = runCatching {
            workspaceListingJson.parseToJsonElement(text.substring(jsonStart, jsonEnd + 1)) as? JsonObject
        }.getOrNull()
        val message = (obj?.get("message") as? JsonPrimitive)?.takeIf { it.isString }?.content?.trim()
        if (!message.isNullOrBlank()) return message
        val error = (obj?.get("error") as? JsonPrimitive)?.takeIf { it.isString }?.content?.trim()
        if (!error.isNullOrBlank()) return error
    }
    return text
}
