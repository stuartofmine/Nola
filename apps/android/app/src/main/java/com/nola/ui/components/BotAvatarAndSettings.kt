// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import android.graphics.Bitmap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import com.nola.R
import com.nola.core.AndroidAgentPermissionMode
import com.nola.ui.screen.chat.permissionModeDescription
import com.nola.ui.screen.chat.permissionModeLabel
import com.nola.ui.screen.chat.reasoningEffortLabel
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AndroidBotSettingsSheet(
    botId: String?,
    onSaved: () -> Unit,
    onDeleted: () -> Unit,
    onDismiss: () -> Unit,
    editor: BotEditorViewModel = hiltViewModel(),
) {
    val session = rememberSaveable(botId) { UUID.randomUUID().toString() }
    LaunchedEffect(session) { editor.open(session, botId) }
    if (session != editor.session) return
    val botCopy = rememberBotEditorStrings()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var discard by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    var cropBitmap by remember { mutableStateOf<Bitmap?>(null) }
    var readingPhoto by remember { mutableStateOf(false) }
    var photoFailed by remember { mutableStateOf(false) }
    var activeDoc by rememberSaveable(botId) { mutableStateOf(BotDocument.Soul) }
    val busy = editor.saving || readingPhoto
    val sheet = rememberGuardedEditorSheetState(busy, editor.dirty) { discard = true }

    fun close() {
        editor.close(session)
        onDismiss()
    }
    fun requestDismiss() {
        when (editorDismissDecision(busy, editor.dirty)) {
            EditorDismissDecision.Allow -> close()
            EditorDismissDecision.Busy -> Unit
            EditorDismissDecision.ConfirmDiscard -> discard = true
        }
    }

    LaunchedEffect(editor.result) {
        when (editor.result) {
            BotEditorResult.Saved -> { onSaved(); close() }
            BotEditorResult.Deleted -> { onDeleted(); close() }
            null -> Unit
        }
    }
    val imagePicker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri == null || busy) return@rememberLauncherForActivityResult
        readingPhoto = true
        photoFailed = false
        scope.launch {
            try {
                cropBitmap = withContext(Dispatchers.IO) { decodeNormalizedBitmapFromUri(context, uri) }
                photoFailed = cropBitmap == null
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                photoFailed = true
            } finally {
                readingPhoto = false
            }
        }
    }

    NolaModalBottomSheet(onDismissRequest = ::requestDismiss, sheetState = sheet) {
        Column(
            Modifier.fillMaxSize().navigationBarsPadding().imePadding()
                .padding(horizontal = 20.dp).testTag("bot.editor"),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = ::requestDismiss, enabled = !busy, modifier = Modifier.testTag("bot.close")) {
                    Icon(Icons.Filled.Close, stringResource(R.string.common_close))
                }
                Text(
                    if (botId == null) botCopy("newBot") else botCopy("settings"),
                    Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                NolaActionButton(
                    onClick = editor::save,
                    enabled = editor.dirty && !busy && editor.draft.fields.name.isNotBlank(),
                    modifier = Modifier.heightIn(min = 44.dp).testTag("bot.save"),
                ) {
                    if (busy) CircularProgressIndicator(Modifier.size(18.dp), color = LocalContentColor.current, strokeWidth = 2.dp)
                    else Text(if (botId == null) botCopy("create") else stringResource(R.string.common_save))
                }
            }
            editor.errorKey?.let { Text(botCopy(it), color = MaterialTheme.colorScheme.error) }
            if (photoFailed) Text(botCopy("photoFailed"), color = MaterialTheme.colorScheme.error)
            when {
                editor.loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
                editor.original == null -> TextButton(onClick = editor::load) { Text(stringResource(R.string.common_retry)) }
                else -> Column(
                    Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    BotIdentityFields(editor.draft.fields, !busy, editor::edit) {
                        try {
                            imagePicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                        } catch (_: android.content.ActivityNotFoundException) {
                            photoFailed = true
                        }
                    }
                    HorizontalDivider()
                    BotCapabilitiesEditor(
                        editor.draft.fields.capabilities,
                        { editor.edit(editor.draft.fields.copy(capabilities = it)) },
                        editor::capabilities,
                    )
                    HorizontalDivider()
                    BotModelSettings(editor, !busy)
                    if (botId != null) {
                        HorizontalDivider()
                        BotWorkspaceEditor(editor, activeDoc, !busy) { activeDoc = it }
                        TextButton(
                            onClick = { remove = true }, enabled = !busy,
                            modifier = Modifier.fillMaxWidth().testTag("bot.remove"),
                        ) { Text(botCopy("removeBot"), color = NolaColors.danger) }
                    }
                }
            }
        }
    }
    cropBitmap?.let { bitmap ->
        AndroidAvatarCropperDialog(
            sourceBitmap = bitmap,
            onConfirm = {
                editor.edit(editor.draft.fields.copy(avatar = it))
                cropBitmap = null
            },
            onDismiss = { cropBitmap = null },
        )
    }
    if (discard) NolaConfirmDialog(
        title = botCopy("discardTitle"), message = botCopy("discardHint"), confirmLabel = botCopy("discard"),
        onDismiss = { discard = false }, onConfirm = ::close,
    )
    if (remove) NolaConfirmDialog(
        title = botCopy("removeNamed", "name" to editor.draft.fields.name),
        message = botCopy("removeConfirmMessage"), confirmLabel = botCopy("removeBot"),
        onDismiss = { remove = false }, onConfirm = { remove = false; editor.remove() },
    )
    editor.conflict?.let { conflict ->
        LaunchedEffect(conflict.doc) { activeDoc = conflict.doc }
        BotDocumentReview(editor, conflict)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BotIdentityFields(fields: BotFields, enabled: Boolean, edit: (BotFields) -> Unit, choosePhoto: () -> Unit) {
    val botCopy = rememberBotEditorStrings()
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        NolaBotAvatarBadge(fields.name, fields.color, fields.avatar, size = 56.dp)
        Column(Modifier.weight(1f)) {
            TextButton(onClick = choosePhoto, enabled = enabled, modifier = Modifier.testTag("bot.photo")) {
                Text(if (fields.avatar == null) botCopy("chooseAvatar") else botCopy("changeAvatar"))
            }
            if (fields.avatar != null) TextButton(onClick = { edit(fields.copy(avatar = null)) }, enabled = enabled) {
                Text(botCopy("clearAvatar"), color = NolaColors.danger)
            }
        }
    }
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
        for ((id, color) in botAccentColors) {
            val selected = fields.color == id
            Box(
                modifier = Modifier.size(44.dp).clip(CircleShape)
                    .semantics { contentDescription = botCopy("color.$id") }
                    .selectable(selected, enabled, Role.RadioButton) { edit(fields.copy(color = id)) }
                    .padding(6.dp).background(color, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                if (selected) Icon(Icons.Filled.Check, null, tint = Color.White, modifier = Modifier.size(20.dp))
            }
        }
    }
    OutlinedTextField(
        fields.name, { edit(fields.copy(name = it)) }, label = { Text(botCopy("botName")) },
        enabled = enabled, singleLine = true, modifier = Modifier.fillMaxWidth().testTag("bot.name"),
    )
    OutlinedTextField(
        fields.description, { edit(fields.copy(description = it)) }, label = { Text(botCopy("botRole")) },
        supportingText = { Text(botCopy("roleHint")) }, enabled = enabled, minLines = 2, maxLines = 6,
        modifier = Modifier.fillMaxWidth().testTag("bot.role"),
    )
    OutlinedTextField(
        fields.tags, { edit(fields.copy(tags = it)) }, label = { Text(botCopy("tags")) },
        enabled = enabled, singleLine = true, modifier = Modifier.fillMaxWidth(),
    )
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled) { edit(fields.copy(enabled = !fields.enabled)) },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(botCopy("enabled"), Modifier.weight(1f))
        NolaSwitch(checked = fields.enabled, onCheckedChange = null, enabled = enabled)
    }
}

@Composable
private fun BotOptionMenu(title: String, selected: String, choices: List<Pair<String, String>>, enabled: Boolean, change: (String) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth()) {
        OutlinedButton(
            onClick = { expanded = true },
            enabled = enabled,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(choices.firstOrNull { it.first == selected }?.second ?: selected, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Icon(Icons.Filled.ExpandMore, null)
        }
        DropdownMenu(expanded, onDismissRequest = { expanded = false }) {
            for ((id, label) in choices) {
                DropdownMenuItem(
                    text = { Text(label) },
                    trailingIcon = { if (id == selected) Icon(Icons.Filled.Check, null) },
                    onClick = { expanded = false; change(id) },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BotModelSettings(editor: BotEditorViewModel, enabled: Boolean) {
    val fields = editor.draft.fields
    val botCopy = rememberBotEditorStrings()
    Text(botCopy("modelReasoning"), style = MaterialTheme.typography.titleMedium)
    BotOptionMenu(
        botCopy("model"), fields.model, listOf("" to botCopy("followDefault")) + editor.modelChoices, enabled,
    ) { editor.edit(fields.copy(model = it)) }
    if (editor.catalogFailed) {
        Text(stringResource(R.string.model_connections_failed), color = MaterialTheme.colorScheme.error)
        TextButton(onClick = editor::loadModels) { Text(stringResource(R.string.common_retry)) }
    }
    val efforts = listOf("none", "minimal", "low", "medium", "high", "xhigh", "max").map { it to reasoningEffortLabel(it) }
    BotOptionMenu(
        botCopy("reasoningEffort"), fields.effort, listOf("" to botCopy("automatic")) + efforts, enabled,
    ) { editor.edit(fields.copy(effort = it)) }
    Text(botCopy("permissionProfile"), style = MaterialTheme.typography.titleMedium)
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        NolaChoiceFilterChip(
            fields.permission.isBlank(), { editor.edit(fields.copy(permission = "")) },
            { Text(botCopy("inherit")) }, enabled = enabled,
        )
        for (mode in AndroidAgentPermissionMode.entries) {
            NolaChoiceFilterChip(
                fields.permission == mode.wireValue, { editor.edit(fields.copy(permission = mode.wireValue)) },
                { Text(stringResource(permissionModeLabel(mode))) }, enabled = enabled,
            )
        }
    }
    AndroidAgentPermissionMode.entries.firstOrNull { it.wireValue == fields.permission }?.let {
        Text(stringResource(permissionModeDescription(it)), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BotWorkspaceEditor(editor: BotEditorViewModel, active: BotDocument, enabled: Boolean, select: (BotDocument) -> Unit) {
    val botCopy = rememberBotEditorStrings()
    Text(botCopy("docs"), style = MaterialTheme.typography.titleMedium)
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for (doc in BotDocument.entries) {
            val changed = editor.draft.docs[doc] != editor.original?.docs?.get(doc)
            NolaChoiceFilterChip(
                active == doc, { select(doc) },
                { Text(doc.fileName + if (changed) " •" else "") },
                enabled = enabled, modifier = Modifier.testTag("bot.tab." + doc.fileName),
            )
        }
    }
    key(active) {
        OutlinedTextField(
            editor.draft.docs.getValue(active), { editor.editDoc(active, it) },
            label = { Text(active.fileName) }, minLines = 5, maxLines = 10, enabled = enabled,
            textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.fillMaxWidth().testTag("bot.document"),
        )
    }
}

@Composable
private fun BotDocumentReview(editor: BotEditorViewModel, conflict: BotDocConflict) {
    val botCopy = rememberBotEditorStrings()
    var discard by remember { mutableStateOf(false) }
    NolaAlertDialog(
        onDismissRequest = { editor.resolve(null) },
        title = { Text(conflict.doc.fileName) },
        text = {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).testTag("bot.review"),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(botCopy("reviewConflict", "doc" to conflict.doc.fileName))
                OutlinedTextField(
                    conflict.latest, {}, readOnly = true, maxLines = 6,
                    label = { Text(botCopy("latest")) }, modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    editor.draft.docs.getValue(conflict.doc), { editor.editDoc(conflict.doc, it) },
                    label = { Text(botCopy("unsaved")) }, minLines = 3, maxLines = 6,
                    modifier = Modifier.fillMaxWidth().testTag("bot.reviewDraft"),
                )
                TextButton(onClick = { discard = true }) { Text(botCopy("useLatest"), color = NolaColors.danger) }
            }
        },
        confirmButton = {
            NolaActionButton(onClick = { editor.resolve(true) }, modifier = Modifier.testTag("bot.merge")) {
                Text(botCopy("continueEditing"))
            }
        },
        dismissButton = { TextButton(onClick = { editor.resolve(null) }) { Text(botCopy("cancel")) } },
    )
    if (discard) NolaConfirmDialog(
        title = botCopy("discardDocs"), message = botCopy("discardHint"), confirmLabel = botCopy("discard"),
        onDismiss = { discard = false }, onConfirm = { editor.resolve(false) },
    )
}
