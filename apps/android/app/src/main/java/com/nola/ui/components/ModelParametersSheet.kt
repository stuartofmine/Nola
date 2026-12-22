package com.nola.ui.components

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.domain.model.ModelParameterLimits
import com.nola.domain.model.ModelParameters
import com.nola.ui.screen.chat.reasoningEffortLabel
import kotlin.math.abs
import kotlin.math.roundToInt

private val REASONING_TIERS = setOf("concise", "balanced", "detailed")

@Composable
fun ModelParametersContent(
    modelName: String, supportsTopK: Boolean, parameters: ModelParameters,
    onUpdate: (ModelParameters) -> Unit, onDismiss: () -> Unit,
    saving: Boolean = false, error: String? = null, dismissOnSubmit: Boolean = true,
    draftVersion: Long = 0, onReload: (() -> Unit)? = null, supportsStreamOutput: Boolean = true,
    reasoningEfforts: List<String> = emptyList(), showBackTopBar: Boolean = false,
    onDirtyChange: ((Boolean) -> Unit)? = null, modifier: Modifier = Modifier,
) {
    val baseline = remember(draftVersion) { parameters }
    val displayLocale = LocalConfiguration.current.locales[0]
    val defaults = remember { ModelParameters() }
    var temperature by rememberSaveable(draftVersion) { mutableFloatStateOf(parameters.temperature.coerceIn(0f, 2f)) }
    var topP by rememberSaveable(draftVersion) { mutableFloatStateOf(parameters.topP.coerceIn(0f, 1f)) }
    var topK by rememberSaveable(draftVersion) { mutableIntStateOf((parameters.topK ?: 40).coerceIn(1, 200)) }
    var remoteTopKText by rememberSaveable(draftVersion) { mutableStateOf(parameters.topK?.toString().orEmpty()) }
    var advancedExpanded by rememberSaveable(draftVersion) { mutableStateOf(false) }
    var maxTokensText by rememberSaveable(draftVersion) { mutableStateOf(parameters.maxCompletionTokens.toString()) }
    var maxContextText by rememberSaveable(draftVersion) { mutableStateOf(parameters.maxContextTokens.toString()) }
    var compactThresholdText by rememberSaveable(draftVersion) { mutableStateOf(parameters.compactThresholdTokens?.toString().orEmpty()) }
    val initialReasoning = baseline.reasoningPreference ?: baseline.reasoningTier ?: "automatic"
    var reasoningPreference by rememberSaveable(draftVersion) { mutableStateOf(parameters.reasoningPreference ?: parameters.reasoningTier ?: "automatic") }
    var enableThinking by rememberSaveable(draftVersion) { mutableStateOf(parameters.enableThinking) }
    var streamOutput by rememberSaveable(draftVersion) { mutableStateOf(parameters.streamOutput) }
    var customPrompt by rememberSaveable(draftVersion) { mutableStateOf(parameters.customSystemPrompt) }
    var showDiscardDialog by rememberSaveable { mutableStateOf(false) }
    var reloadAfterDiscard by rememberSaveable { mutableStateOf(false) }

    val dirty = abs(temperature - baseline.temperature) > 0.004f || abs(topP - baseline.topP) > 0.004f ||
        (if (supportsTopK) topK != (baseline.topK ?: 40) else remoteTopKText.trim() != baseline.topK?.toString().orEmpty()) ||
        maxTokensText != baseline.maxCompletionTokens.toString() || maxContextText != baseline.maxContextTokens.toString() ||
        compactThresholdText != baseline.compactThresholdTokens?.toString().orEmpty() || reasoningPreference != initialReasoning ||
        enableThinking != baseline.enableThinking || streamOutput != baseline.streamOutput || customPrompt != baseline.customSystemPrompt
    LaunchedEffect(dirty) { onDirtyChange?.invoke(dirty) }

    val maxTokensValue = maxTokensText.toIntOrNull()
    val maxContextValue = maxContextText.toIntOrNull()
    val compactValue = compactThresholdText.trim().takeIf(String::isNotEmpty)?.toIntOrNull()
    val compactValid = compactThresholdText.trim().isEmpty() || (compactValue != null && compactValue in 1_024..ModelParameterLimits.remoteContextTokens.last)
    val remoteTopKValue = remoteTopKText.trim().takeIf(String::isNotEmpty)?.toIntOrNull()
    val remoteTopKValid = supportsTopK || remoteTopKText.trim().isEmpty() || (remoteTopKValue != null && remoteTopKValue in 1..1_000)
    val valid = maxTokensValue != null && maxTokensValue in ModelParameterLimits.outputTokens &&
        maxContextValue != null && maxContextValue in ModelParameterLimits.remoteContextTokens && compactValid && remoteTopKValid
    val requestDismiss = { if (!saving) { reloadAfterDiscard = false; if (dirty) showDiscardDialog = true else onDismiss() } }
    val resetToDefaults = {
        temperature = defaults.temperature.coerceIn(0f, 2f); topP = defaults.topP.coerceIn(0f, 1f)
        topK = (defaults.topK ?: 40).coerceIn(1, 200); remoteTopKText = defaults.topK?.toString().orEmpty()
        maxTokensText = defaults.maxCompletionTokens.toString(); maxContextText = defaults.maxContextTokens.toString()
        compactThresholdText = defaults.compactThresholdTokens?.toString().orEmpty()
        reasoningPreference = defaults.reasoningPreference ?: defaults.reasoningTier ?: "automatic"
        enableThinking = defaults.enableThinking; streamOutput = defaults.streamOutput; customPrompt = defaults.customSystemPrompt
    }
    val listState = rememberLazyListState()
    LaunchedEffect(error, saving) { if (error != null && !saving) listState.animateScrollToItem(0) }
    if (showBackTopBar) BackHandler(onBack = requestDismiss)

    Column(modifier) {
        if (showBackTopBar) {
            NolaTopAppBar(title = stringResource(R.string.models_parameters_title, modelName), onBack = requestDismiss) {
                TextButton(onClick = resetToDefaults, enabled = !saving) { Text(stringResource(R.string.models_parameters_reset)) }
            }
        }
        LazyColumn(
            state = listState,
            modifier = Modifier.testTag("model-parameters-list").weight(1f).padding(horizontal = 24.dp, vertical = if (showBackTopBar) 12.dp else 20.dp),
        ) {
            item {
                if (!showBackTopBar) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(R.string.models_parameters_title, modelName), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                        TextButton(onClick = resetToDefaults, enabled = !saving) { Text(stringResource(R.string.models_parameters_reset)) }
                    }
                }
                if (error != null) {
                    Text(error, color = MaterialTheme.colorScheme.error, modifier = Modifier.testTag("model-parameters-error").semantics { liveRegion = LiveRegionMode.Polite })
                    if (onReload != null) TextButton(enabled = !saving, onClick = {
                        if (dirty) { reloadAfterDiscard = true; showDiscardDialog = true } else onReload()
                    }) { Text(stringResource(R.string.common_refresh)) }
                }
                if (!showBackTopBar) Spacer(Modifier.height(16.dp))
            }
            item {
                Text(stringResource(R.string.models_limits), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.height(8.dp))
                NumericParameterField(stringResource(R.string.models_max_output), maxTokensText, "${ModelParameterLimits.outputTokens.first} ... ${ModelParameterLimits.outputTokens.last}", false, !saving, maxTokensValue == null || maxTokensValue !in ModelParameterLimits.outputTokens) { maxTokensText = it }
                NumericParameterField(stringResource(R.string.models_max_context), maxContextText, "${ModelParameterLimits.remoteContextTokens.first} ... ${ModelParameterLimits.remoteContextTokens.last}", false, !saving, maxContextValue == null || maxContextValue !in ModelParameterLimits.remoteContextTokens) { maxContextText = it }
                NumericParameterField(stringResource(R.string.models_compact_threshold), compactThresholdText, stringResource(R.string.models_compact_threshold_hint), false, !saving, !compactValid, stringResource(R.string.models_compact_threshold_placeholder)) { compactThresholdText = it }
                Spacer(Modifier.height(12.dp))
            }
            item {
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { advancedExpanded = !advancedExpanded }.heightIn(min = 48.dp).testTag("model-parameters-advanced-toggle"),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(stringResource(R.string.models_advanced_settings), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                    Icon(if (advancedExpanded) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                }
                if (advancedExpanded) {
                    Spacer(Modifier.height(8.dp))
                    SliderParameterField(stringResource(R.string.models_temperature), String.format(displayLocale, "%.2f", temperature), temperature, 0f..2f, !saving) { temperature = (it * 20f).roundToInt() / 20f }
                    SliderParameterField(stringResource(R.string.models_top_p), String.format(displayLocale, "%.2f", topP), topP, 0f..1f, !saving) { topP = (it * 20f).roundToInt() / 20f }
                    if (supportsTopK) SliderParameterField(stringResource(R.string.models_top_k), topK.toString(), topK.toFloat(), 1f..200f, !saving) { topK = it.roundToInt().coerceIn(1, 200) }
                    else NumericParameterField(stringResource(R.string.models_top_k), remoteTopKText, "1 ... 1000", false, !saving, !remoteTopKValid) { remoteTopKText = it }
                }
            }
            if (reasoningEfforts.isNotEmpty()) {
                item {
                    Spacer(Modifier.height(12.dp))
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(R.string.models_reasoning_effort), style = MaterialTheme.typography.titleSmall)
                        for (effort in (listOf("automatic") + reasoningEfforts).distinct()) {
                            NolaRadioOption(reasoningEffortLabel(effort), reasoningPreference == effort, enabled = !saving, modifier = Modifier.testTag("model-reasoning-$effort")) { reasoningPreference = effort }
                        }
                    }
                }
            }
            item {
                Spacer(Modifier.height(16.dp))
                SwitchParameterRow(enableThinking, !saving, { enableThinking = it }) {
                    Text(stringResource(R.string.models_show_thinking), style = MaterialTheme.typography.bodyMedium)
                    Text(stringResource(R.string.models_show_thinking_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Spacer(Modifier.height(16.dp))
                OutlinedTextField(
                    value = customPrompt, enabled = !saving, onValueChange = { customPrompt = it },
                    label = { Text(stringResource(R.string.models_custom_system_prompt)) }, modifier = Modifier.fillMaxWidth(), minLines = 3, maxLines = 6,
                )
            }
            if (supportsStreamOutput) {
                item {
                    Spacer(Modifier.height(12.dp))
                    SwitchParameterRow(streamOutput, !saving, { streamOutput = it }, Modifier.testTag("model-parameters-stream")) {
                        Text(stringResource(R.string.chat_stream_output))
                    }
                }
            }
            item { Spacer(Modifier.height(16.dp)) }
        }
        Button(
            onClick = {
                onUpdate(baseline.copy(
                    temperature = temperature, topP = topP, topK = if (supportsTopK) topK else remoteTopKValue,
                    maxCompletionTokens = maxTokensValue ?: baseline.maxCompletionTokens, maxContextTokens = maxContextValue ?: baseline.maxContextTokens,
                    compactThresholdTokens = compactValue,
                    reasoningTier = when { reasoningPreference == initialReasoning -> baseline.reasoningTier; reasoningPreference in REASONING_TIERS -> reasoningPreference; else -> null },
                    reasoningPreference = when { reasoningPreference == initialReasoning -> baseline.reasoningPreference; reasoningPreference in REASONING_TIERS -> null; else -> reasoningPreference },
                    enableThinking = enableThinking, streamOutput = streamOutput, customSystemPrompt = customPrompt.trim(),
                ))
                if (dismissOnSubmit) onDismiss()
            },
            shape = NolaDialogTokens.buttonShape, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(enabled = dirty && valid && !saving),
            elevation = nolaFlatButtonElevation(),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 12.dp).heightIn(min = 48.dp).testTag("model-parameters-save"),
            enabled = dirty && valid && !saving,
        ) { Text(stringResource(R.string.models_save_parameters)) }
    }
    if (showDiscardDialog) {
        DiscardChangesDialog(
            onDiscard = { if (!saving) { showDiscardDialog = false; if (reloadAfterDiscard) onReload?.invoke() else onDismiss(); reloadAfterDiscard = false } },
            onKeepEditing = { showDiscardDialog = false; reloadAfterDiscard = false },
        )
    }
}

@Composable
private fun SwitchParameterRow(checked: Boolean, enabled: Boolean, onCheckedChange: (Boolean) -> Unit, modifier: Modifier = Modifier, label: @Composable ColumnScope.() -> Unit) =
    Row(modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).toggleable(checked, enabled, Role.Switch, onCheckedChange).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), content = label)
        NolaSwitch(checked = checked, onCheckedChange = null, enabled = enabled)
    }

@Composable
private fun SliderParameterField(label: String, valueText: String, value: Float, valueRange: ClosedFloatingPointRange<Float>, enabled: Boolean, onValueChange: (Float) -> Unit) =
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            Text(valueText, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
        }
        Slider(value = value, onValueChange = onValueChange, valueRange = valueRange, enabled = enabled, modifier = Modifier.fillMaxWidth())
    }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ModelParametersSheet(
    modelName: String, supportsTopK: Boolean, parameters: ModelParameters,
    onUpdate: (ModelParameters) -> Unit, onDismiss: () -> Unit,
    saving: Boolean = false, error: String? = null, dismissOnSubmit: Boolean = true,
    draftVersion: Long = 0, onReload: (() -> Unit)? = null, supportsStreamOutput: Boolean = true, reasoningEfforts: List<String> = emptyList(),
) {
    var dirty by remember(draftVersion) { mutableStateOf(false) }
    var showDiscardDialog by rememberSaveable { mutableStateOf(false) }
    val requestDismiss = { if (!saving) { if (dirty) showDiscardDialog = true else onDismiss() } }
    val currentSaving by rememberUpdatedState(saving); val currentDirty by rememberUpdatedState(dirty)
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { target ->
        when { target != SheetValue.Hidden -> true; currentSaving -> false; currentDirty -> { showDiscardDialog = true; false }; else -> true }
    })
    NolaModalBottomSheet(modifier = Modifier.dismissImeOnBlankTap(), onDismissRequest = requestDismiss, sheetState = sheetState) {
        ModelParametersContent(
            modelName, supportsTopK, parameters, onUpdate, onDismiss, saving, error, dismissOnSubmit,
            draftVersion, onReload, supportsStreamOutput, reasoningEfforts, showBackTopBar = false,
            onDirtyChange = { dirty = it }, modifier = Modifier.fillMaxHeight(0.92f).imePadding().navigationBarsPadding(),
        )
    }
    if (showDiscardDialog) DiscardChangesDialog(onDiscard = { if (!saving) { showDiscardDialog = false; onDismiss() } }, onKeepEditing = { showDiscardDialog = false })
}

@Composable
internal fun DiscardChangesDialog(onDiscard: () -> Unit, onKeepEditing: () -> Unit) = NolaAlertDialog(
    onDismissRequest = onKeepEditing,
    title = { Text(stringResource(R.string.models_discard_changes_title)) },
    text = { Text(stringResource(R.string.ui_unsaved_changes)) },
    confirmButton = { NolaActionButton(onClick = onDiscard, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) { Text(stringResource(R.string.models_discard_changes_action)) } },
    dismissButton = { TextButton(onClick = onKeepEditing) { Text(stringResource(R.string.models_keep_editing)) } },
)

@Composable
fun NumericParameterField(
    label: String, value: String, rangeText: String, allowDecimal: Boolean,
    enabled: Boolean = true, isError: Boolean = false, placeholder: String? = null, onValueChange: (String) -> Unit,
) = OutlinedTextField(
    value = value, onValueChange = onValueChange, enabled = enabled, isError = isError,
    label = { Text(label) }, placeholder = placeholder?.let { { Text(it) } }, supportingText = { Text(rangeText) }, singleLine = true,
    keyboardOptions = KeyboardOptions(keyboardType = if (allowDecimal) KeyboardType.Decimal else KeyboardType.Number),
    modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
)
