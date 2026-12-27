// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R

@Composable
internal fun ForgetHostPairingDialog(onConfirm: () -> Unit, onDismiss: () -> Unit) {
    NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.chat_host_pairing_forget_confirm_title)) },
        text = { Text(stringResource(R.string.chat_host_pairing_forget_confirm_message)) },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
        confirmButton = {
            Button(
                onClick = onConfirm,
                shape = NolaDialogTokens.buttonShape,
                colors = nolaDestructiveButtonColors(),
                border = nolaDestructiveButtonBorder(),
                elevation = nolaFlatButtonElevation(),
                modifier = Modifier.heightIn(min = 44.dp),
            ) {
                Text(stringResource(R.string.chat_host_pairing_forget_confirm_action))
            }
        }
    )
}
