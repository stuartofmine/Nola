// SPDX-License-Identifier: AGPL-3.0-only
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

/** Both readers already show selectable text. Keep them open if the OS refuses the write. */
internal fun Context.copyReaderText(text: String, label: String): Boolean {
    val success = clipboardCopySucceeded {
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText(label, text))
    }
    if (!success) android.widget.Toast.makeText(this, R.string.chat_copy_manually, android.widget.Toast.LENGTH_SHORT).show()
    return success
}

/** Persistent external action; copy failures retain selectable text instead of claiming success. */
@Composable
internal fun MessageCopyAction(text: String, modifier: Modifier = Modifier, compact: Boolean = false) {
    MessageCopyAction(text, modifier, compact, enabled = text.isNotBlank()) { it }
}

/** Serialize structured content only at the tap, using the revision currently on screen. */
@Composable
internal fun <T> MessageCopyAction(
    value: T,
    modifier: Modifier = Modifier,
    compact: Boolean = false,
    enabled: Boolean = true,
    serialize: (T) -> String,
) {
    val context = LocalContext.current
    val haptics = rememberNolaHaptics()
    var manualText by remember { mutableStateOf<String?>(null) }
    var copied by remember(value) { mutableStateOf(false) }
    var copyAttempt by remember { mutableStateOf(0) }
    LaunchedEffect(copied, copyAttempt) {
        if (copied) { kotlinx.coroutines.delay(1800); copied = false }
    }
    val compactDescription = if (compact) {
        stringResource(if (copied) R.string.chat_message_copied else R.string.chat_message_action_copy)
    } else null
    TextButton(onClick = {
        copyAttempt += 1
        val captured = serialize(value)
        // setPrimaryClip throwing is the only failure signal; reading the clip back triggers the
        // Android 12+ "pasted from clipboard" privacy toast and is unnecessary.
        val success = clipboardCopySucceeded {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            clipboard.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.chat_message_actions_title), captured))
        }
        copied = success
        if (success) haptics.success() else manualText = captured
    }, enabled = enabled, modifier = modifier
        .then(if (compact) Modifier.size(48.dp) else Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp))
        .then(if (compactDescription != null) Modifier.semantics { contentDescription = compactDescription } else Modifier),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 8.dp, vertical = 4.dp),
        colors = ButtonDefaults.textButtonColors(
            containerColor = Color.Transparent,
            contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            disabledContainerColor = Color.Transparent,
        )) {
        AnimatedContent(
            targetState = copied,
            transitionSpec = {
                fadeIn(nolaTween(NolaMotion.fast)) togetherWith
                    fadeOut(nolaTween(NolaMotion.fast))
            },
            label = "message-copy-icon",
        ) { isCopied ->
            if (isCopied) {
                Icon(
                    Icons.Filled.Check,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.primary,
                )
            } else {
                Icon(
                    androidx.compose.ui.res.painterResource(R.drawable.nola_copy),
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        if (!compact) {
            Spacer(Modifier.width(5.dp))
            Text(
                stringResource(if (copied) R.string.chat_message_copied else R.string.chat_message_action_copy),
                style = MaterialTheme.typography.labelMedium,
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
    androidx.compose.material3.IconButton(
        onClick = { showDialog = true },
        enabled = text.isNotBlank(),
        modifier = modifier.size(48.dp).testTag("chat.message.raw.$messageId"),
    ) {
        Icon(Icons.Filled.Code, stringResource(R.string.chat_message_action_raw), Modifier.size(18.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant)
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
                    copied = context.copyReaderText(text, context.getString(R.string.chat_message_action_raw))
                    if (copied) haptics.success()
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
