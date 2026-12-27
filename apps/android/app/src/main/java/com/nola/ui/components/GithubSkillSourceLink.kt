// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import com.nola.domain.model.UploadedContent
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

@Composable
internal fun GithubSkillSourceLink(skill: UploadedContent?) {
    val reference = skill?.canonicalSkillRecord?.get("instructions_ref")?.jsonPrimitive?.contentOrNull ?: return
    val prefix = "nola://github-skills/"
    if (!reference.startsWith(prefix)) return
    val path = reference.removePrefix(prefix).trim()
    if (!isValidGithubSkillPath(path)) return
    val uri = LocalUriHandler.current
    TextButton(onClick = { runCatching { uri.openUri("https://github.com/$path") } }, modifier = Modifier.testTag("skill.editor.github")) {
        Text("GitHub · " + path.substringBefore("/tree/"))
    }
}

internal fun isValidGithubSkillPath(path: String): Boolean {
    if (path.isEmpty() || path.startsWith("/") || path.contains("://") || path.any(Char::isWhitespace)) {
        return false
    }
    if (path.contains('?') || path.contains('#') || path.contains('\\')) {
        return false
    }
    val segments = path.split('/')
    if (segments.size < 2) return false
    if (segments.any { it.isEmpty() || it == "." || it == ".." }) return false
    val ownerRepoPattern = Regex("^[A-Za-z0-9._-]+$")
    return ownerRepoPattern.matches(segments[0]) && ownerRepoPattern.matches(segments[1])
}
