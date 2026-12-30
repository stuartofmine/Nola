// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.CoreAction

/** A compact button for something Core offers in a list. */
@Composable
internal fun CoreActionButton(action: CoreAction, primary: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    Button(
        onClick, Modifier.heightIn(min = 40.dp), enabled = enabled, shape = NolaDialogTokens.buttonShape, elevation = nolaFlatButtonElevation(),
        colors = if (primary) nolaPrimaryButtonColors() else nolaOptionButtonColors(),
        border = if (primary) nolaPrimaryButtonBorder(enabled) else nolaOptionButtonBorder(),
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
    ) {
        Text(action.label, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium,
            color = if (!primary && action.style == "destructive") {
                val base = MaterialTheme.colorScheme.error
                if (enabled) base else base.copy(alpha = 0.38f)
            } else {
                Color.Unspecified
            })
    }
}

/** Asks what Core wants asked before the action runs. */
@Composable
internal fun CoreActionQuestion(action: CoreAction, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    val question = action.confirm ?: return
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(question.title) },
        text = { Text(question.text) },
        confirmButton = {
            NolaActionButton(onClick = { onDismiss(); onConfirm() }, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) { Text(action.label) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}
