package com.nola.ui.screen.chat

import com.nola.ui.components.NolaTextField
import com.nola.ui.components.dismissImeOnBlankTap
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.GithubSkillSourceLink
import com.nola.ui.components.DiscardChangesDialog
import com.nola.domain.model.UploadedContent
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
internal fun ChatSkillEditorDialog(
    original: UploadedContent?,
    onSave: suspend (UploadedContent?, String, String, String) -> Unit,
    onDismiss: () -> Unit,
) {
    val templateName = stringResource(R.string.chat_new_skill)
    val templateContent = stringResource(R.string.chat_new_skill_template)
    val failureText = stringResource(R.string.chat_save_failed)
    val baseline = remember(original?.resourceId, original?.name) { original }
    val editorKey = baseline?.resourceId ?: baseline?.name
    var name by rememberSaveable(editorKey) { mutableStateOf(baseline?.name ?: templateName) }
    var description by rememberSaveable(editorKey) { mutableStateOf(baseline?.description ?: "") }
    var content by rememberSaveable(editorKey) { mutableStateOf(baseline?.content ?: templateContent) }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    var discard by rememberSaveable(editorKey) { mutableStateOf(false) }
    val dirty = name != (baseline?.name ?: templateName) ||
        description != (baseline?.description ?: "") ||
        content != (baseline?.content ?: templateContent)
    val requestDismiss = { if (!saving) { if (dirty) discard = true else onDismiss() } }
    if (discard) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { discard = false })
    val scope = rememberCoroutineScope()
    com.nola.ui.components.NolaAlertDialog(
        modifier = Modifier.dismissImeOnBlankTap().imePadding(),
        onDismissRequest = requestDismiss,
        title = { Text(stringResource(R.string.chat_skill_content)) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                GithubSkillSourceLink(original)
                NolaTextField(name, { name = it }, enabled = !saving, singleLine = true,
                    label = { Text(stringResource(R.string.chat_skill_name)) },
                    modifier = Modifier.fillMaxWidth().testTag("chat.skill.editor.name"))
                Spacer(Modifier.height(12.dp))
                NolaTextField(description, { description = it }, enabled = !saving, maxLines = 3,
                    label = { Text(stringResource(R.string.chat_skill_description)) },
                    modifier = Modifier.fillMaxWidth().testTag("chat.skill.editor.description"))
                Spacer(Modifier.height(12.dp))
                NolaTextField(content, { content = it }, enabled = !saving, minLines = 6, maxLines = 12,
                    label = { Text(stringResource(R.string.chat_skill_content)) },
                    modifier = Modifier.fillMaxWidth().testTag("chat.skill.editor.content"))
                if (failed) {
                    Text(failureText, color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("chat.skill.editor.error"))
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !saving && name.isNotBlank() && content.isNotBlank(),
                modifier = Modifier.testTag("chat.skill.editor.save"), onClick = {
                    saving = true
                    failed = false
                    scope.launch {
                        try {
                            onSave(baseline, name.trim(), description.trim(), content)
                            onDismiss()
                        } catch (error: Exception) {
                            if (error is CancellationException) throw error
                            failed = true
                        } finally {
                            saving = false
                        }
                    }
                }) {
                if (saving) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                else Text(stringResource(R.string.common_save))
            }
        },
        dismissButton = {
            TextButton(onClick = requestDismiss, enabled = !saving,
                modifier = Modifier.testTag("chat.skill.editor.cancel")) {
                Text(stringResource(R.string.common_cancel))
            }
        },
    )
}
