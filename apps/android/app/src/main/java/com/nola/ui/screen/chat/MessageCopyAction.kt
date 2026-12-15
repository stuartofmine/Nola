// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.chat

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.nolaTween
import com.nola.ui.components.rememberNolaHaptics

/** A clipboard write counts as successful when it completes without throwing. */
internal inline fun clipboardCopySucceeded(write: () -> Unit): Boolean = runCatching(write).isSuccess

/** Persistent external action; copy failures retain selectable text instead of claiming success. */
@Composable
internal fun MessageCopyAction(text: String, modifier: Modifier = Modifier, compact: Boolean = false) {
    val context = LocalContext.current
    val haptics = rememberNolaHaptics()
    var manualText by remember(text) { mutableStateOf<String?>(null) }
    var copied by remember(text) { mutableStateOf(false) }
    var copyAttempt by remember(text) { mutableStateOf(0) }
    LaunchedEffect(copied, copyAttempt) {
        if (copied) { kotlinx.coroutines.delay(1800); copied = false }
    }
    val compactDescription = if (compact) {
        stringResource(if (copied) R.string.chat_message_copied else R.string.chat_message_action_copy)
    } else null
    TextButton(onClick = {
        copyAttempt += 1
        val captured = text
        // setPrimaryClip throwing is the only failure signal; reading the clip back triggers the
        // Android 12+ "pasted from clipboard" privacy toast and is unnecessary.
        val success = clipboardCopySucceeded {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            clipboard.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.chat_message_actions_title), captured))
        }
        copied = success
        if (success) haptics.success() else manualText = captured
    }, enabled = text.isNotBlank(), modifier = modifier
        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
        .then(if (compactDescription != null) Modifier.semantics { contentDescription = compactDescription } else Modifier),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 8.dp, vertical = 4.dp),
        colors = ButtonDefaults.textButtonColors(containerColor = Color.Transparent, disabledContainerColor = Color.Transparent)) {
        AnimatedContent(
            targetState = copied,
            transitionSpec = {
                fadeIn(nolaTween(NolaMotion.fast)) togetherWith
                    fadeOut(nolaTween(NolaMotion.fast))
            },
            label = "message-copy-icon",
        ) { isCopied ->
            Icon(
                if (isCopied) Icons.Filled.Check else Icons.Filled.ContentCopy,
                contentDescription = null,
                modifier = Modifier.size(15.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (!compact) {
            Spacer(Modifier.width(5.dp))
            Text(
                stringResource(if (copied) R.string.chat_message_copied else R.string.chat_message_action_copy),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
    manualText?.let { captured ->
        com.nola.ui.components.NolaAlertDialog(onDismissRequest = { manualText = null },
            title = { Text(stringResource(R.string.chat_copy_manually)) },
            text = { Column(Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState())) {
                SelectionContainer { Text(captured, style = MaterialTheme.typography.bodyLarge) }
            } },
            confirmButton = { TextButton(onClick = { manualText = null }) { Text(stringResource(R.string.common_done)) } })
    }
}

/** Opens a selectable monospace raw-output sheet so users can inspect or partially copy raw Markdown. */
@Composable
internal fun MessageRawOutputAction(text: String, messageId: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val haptics = rememberNolaHaptics()
    var showDialog by remember(messageId) { mutableStateOf(false) }
    var copied by remember(messageId) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            kotlinx.coroutines.delay(1800)
            copied = false
        }
    }
    TextButton(
        onClick = { showDialog = true },
        enabled = text.isNotBlank(),
        modifier = modifier
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .testTag("chat.message.raw.$messageId"),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 8.dp, vertical = 4.dp),
        colors = ButtonDefaults.textButtonColors(containerColor = Color.Transparent, disabledContainerColor = Color.Transparent),
    ) {
        Icon(
            Icons.Filled.Code,
            contentDescription = null,
            modifier = Modifier.size(15.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.width(5.dp))
        Text(
            stringResource(R.string.chat_message_action_raw),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    if (showDialog) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { showDialog = false },
            title = { Text(stringResource(R.string.chat_message_action_raw)) },
            text = {
                Column(Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState())) {
                    SelectionContainer {
                        Text(
                            text = text,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = {
                    val success = clipboardCopySucceeded {
                        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        clipboard.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.chat_message_action_raw), text))
                    }
                    copied = success
                    if (success) haptics.success()
                }) {
                    Text(stringResource(if (copied) R.string.chat_message_copied else R.string.chat_message_action_copy))
                }
            },
            confirmButton = {
                TextButton(onClick = { showDialog = false }) {
                    Text(stringResource(R.string.common_done))
                }
            },
        )
    }
}
