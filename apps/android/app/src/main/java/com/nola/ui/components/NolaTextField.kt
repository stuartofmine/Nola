// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.components

import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import com.nola.ui.theme.NolaContinuousShape

/** The app's form field: a filled 12 dp panel with a quiet edge that darkens on focus. Its name stays inside. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NolaTextField(
    value: String, onValueChange: (String) -> Unit, modifier: Modifier = Modifier,
    enabled: Boolean = true, readOnly: Boolean = false, textStyle: TextStyle = MaterialTheme.typography.bodyMedium,
    label: @Composable (() -> Unit)? = null, placeholder: @Composable (() -> Unit)? = null,
    leadingIcon: @Composable (() -> Unit)? = null, trailingIcon: @Composable (() -> Unit)? = null,
    prefix: @Composable (() -> Unit)? = null, suffix: @Composable (() -> Unit)? = null,
    supportingText: @Composable (() -> Unit)? = null, isError: Boolean = false,
    visualTransformation: VisualTransformation = VisualTransformation.None,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default, keyboardActions: KeyboardActions = KeyboardActions.Default,
    singleLine: Boolean = false, maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE, minLines: Int = 1,
    shape: Shape = NolaContinuousShape(NolaRadius.md), colors: TextFieldColors = nolaTextFieldColors(),
) {
    val interactions = remember { MutableInteractionSource() }
    CompositionLocalProvider(LocalTextSelectionColors provides colors.textSelectionColors) {
        BasicTextField(
            value, onValueChange, modifier.nolaField(label != null, isError), enabled, readOnly, fieldStyle(textStyle, enabled),
            keyboardOptions, keyboardActions, singleLine, maxLines, minLines, visualTransformation,
            interactionSource = interactions, cursorBrush = SolidColor(if (isError) colors.errorCursorColor else colors.cursorColor),
        ) { inner ->
            FieldFrame(value, inner, enabled, singleLine, visualTransformation, interactions, isError, label, placeholder,
                leadingIcon, trailingIcon, prefix, suffix, supportingText, shape, colors)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NolaTextField(
    value: TextFieldValue, onValueChange: (TextFieldValue) -> Unit, modifier: Modifier = Modifier,
    enabled: Boolean = true, readOnly: Boolean = false, textStyle: TextStyle = MaterialTheme.typography.bodyMedium,
    label: @Composable (() -> Unit)? = null, placeholder: @Composable (() -> Unit)? = null,
    leadingIcon: @Composable (() -> Unit)? = null, trailingIcon: @Composable (() -> Unit)? = null,
    supportingText: @Composable (() -> Unit)? = null, isError: Boolean = false,
    visualTransformation: VisualTransformation = VisualTransformation.None,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default, keyboardActions: KeyboardActions = KeyboardActions.Default,
    singleLine: Boolean = false, maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE, minLines: Int = 1,
    shape: Shape = NolaContinuousShape(NolaRadius.md), colors: TextFieldColors = nolaTextFieldColors(),
) {
    val interactions = remember { MutableInteractionSource() }
    CompositionLocalProvider(LocalTextSelectionColors provides colors.textSelectionColors) {
        BasicTextField(
            value, onValueChange, modifier.nolaField(label != null, isError), enabled, readOnly, fieldStyle(textStyle, enabled),
            keyboardOptions, keyboardActions, singleLine, maxLines, minLines, visualTransformation,
            interactionSource = interactions, cursorBrush = SolidColor(if (isError) colors.errorCursorColor else colors.cursorColor),
        ) { inner ->
            FieldFrame(value.text, inner, enabled, singleLine, visualTransformation, interactions, isError, label, placeholder,
                leadingIcon, trailingIcon, null, null, supportingText, shape, colors)
        }
    }
}

/** Material's filled layout, which keeps the name inside, with the edge of its outlined field. The
 * outlined layout cuts the name out of the edge, and the cut shows on a filled panel. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FieldFrame(
    text: String, inner: @Composable () -> Unit, enabled: Boolean, singleLine: Boolean, transformation: VisualTransformation,
    interactions: InteractionSource, isError: Boolean, label: @Composable (() -> Unit)?, placeholder: @Composable (() -> Unit)?,
    leadingIcon: @Composable (() -> Unit)?, trailingIcon: @Composable (() -> Unit)?, prefix: @Composable (() -> Unit)?,
    suffix: @Composable (() -> Unit)?, supportingText: @Composable (() -> Unit)?, shape: Shape, colors: TextFieldColors,
) = TextFieldDefaults.DecorationBox(
    value = text, innerTextField = inner, enabled = enabled, singleLine = singleLine, visualTransformation = transformation,
    interactionSource = interactions, isError = isError, label = label?.let { { it() } }, placeholder = placeholder,
    leadingIcon = leadingIcon, trailingIcon = trailingIcon, prefix = prefix, suffix = suffix, supportingText = supportingText,
    shape = shape, colors = colors,
    container = { OutlinedTextFieldDefaults.Container(enabled, isError, interactions, Modifier, colors, shape) },
)

@Composable
private fun Modifier.nolaField(named: Boolean, isError: Boolean): Modifier {
    val invalid = androidx.compose.ui.res.stringResource(androidx.compose.ui.R.string.default_error_message)
    return semantics(mergeDescendants = named) { if (isError) error(invalid) }
        .defaultMinSize(TextFieldDefaults.MinWidth, TextFieldDefaults.MinHeight)
}

@Composable
private fun fieldStyle(style: TextStyle, enabled: Boolean): TextStyle = if (style.color != Color.Unspecified) style
    else style.copy(color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else 0.38f))

@Composable
private fun nolaTextFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedContainerColor = MaterialTheme.colorScheme.surface,
    unfocusedContainerColor = MaterialTheme.colorScheme.surface,
    disabledContainerColor = NolaColors.rowFill,
    errorContainerColor = MaterialTheme.colorScheme.surface,
    focusedBorderColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.55f),
    unfocusedBorderColor = MaterialTheme.colorScheme.outline.copy(alpha = 0.38f),
    disabledBorderColor = NolaColors.hairlineBorder,
    focusedLabelColor = MaterialTheme.colorScheme.onSurfaceVariant,
    unfocusedLabelColor = MaterialTheme.colorScheme.onSurfaceVariant,
    unfocusedPlaceholderColor = NolaColors.inkMuted,
    focusedPlaceholderColor = NolaColors.inkMuted,
)
