// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.models

import com.nola.ui.components.NolaDisclosureChevron
import com.nola.ui.components.NolaSize
import com.nola.ui.components.NolaGroup
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.clickable
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.data.local.SubagentRoutingConfig
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaDisclosureBar
import com.nola.ui.components.NolaDropdownBar
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.theme.NolaIcons

internal const val MODEL_SUBAGENT_ROUTING_CARD_TEST_TAG = "models.subagent_routing.card"
internal const val MODEL_SUBAGENT_ROUTING_TOGGLE_TEST_TAG = "models.subagent_routing.toggle"
internal const val MODEL_SUBAGENT_ROUTING_DEFAULT_TEST_TAG = "models.subagent_routing.default"
internal const val MODEL_SUBAGENT_ROUTING_FAST_TEST_TAG = "models.subagent_routing.fast"
internal const val MODEL_SUBAGENT_ROUTING_STRONG_TEST_TAG = "models.subagent_routing.strong"
internal const val MODEL_SUBAGENT_ROUTING_IMAGE_TEST_TAG = "models.subagent_routing.image"
internal const val MODEL_SUBAGENT_ROUTING_VIDEO_TEST_TAG = "models.subagent_routing.video"
internal const val MODEL_SUBAGENT_ROUTING_ERROR_TEST_TAG = "models.subagent_routing.error"
internal const val MODEL_SUBAGENT_ROUTING_RETRY_TEST_TAG = "models.subagent_routing.retry"

internal data class SubagentRoutingModelOption(
    val value: String,
    val label: String,
)

internal fun buildSubagentRoutingModelOptions(state: ModelsUiState): List<SubagentRoutingModelOption> {
    val seen = LinkedHashSet<String>()
    val options = mutableListOf<SubagentRoutingModelOption>()
    fun addOption(id: String, displayName: String, modelName: String = id, endpointHost: String? = null) {
        val cleanId = id.trim()
        if (cleanId.isEmpty() || !seen.add(cleanId)) return
        // The stable routing key may still be the model's original name after
        // an edit. Show the current model and the same host as Connections.
        val label = listOfNotNull(displayName, modelName, endpointHost)
            .map { it.trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase() }
            .joinToString(" · ").ifEmpty { cleanId }
        options.add(SubagentRoutingModelOption(value = cleanId, label = label))
    }
    if (state.subagentRoutingUsesHost) {
        if (!state.activeHostOnline) return emptyList()
        state.hostModelProfiles.forEach { profile ->
            val id = profile.profileId.trim().ifEmpty { profile.modelName.trim() }
            addOption(id, profile.displayName, profile.modelName)
        }
    } else {
        state.configuredApiModels.forEach { addOption(it.selectionId, it.name, it.id, it.endpointHost) }
        state.chatGptPlan?.takeIf { it.state == "connected" }?.models?.forEach { addOption(it.id, it.name) }
        state.installedLocalModels.forEach { addOption(it.id, it.name) }
    }
    // Two profiles may use the same model on different paths of one host.
    // Keep them distinguishable without exposing endpoint paths or credentials.
    val counts = options.groupingBy { it.label }.eachCount()
    return options.map { option ->
        if (counts.getValue(option.label) > 1) option.copy(label = "${option.label} · ${option.value}") else option
    }
}

@Composable
internal fun SubagentRoutingSection(
    config: SubagentRoutingConfig,
    owner: String,
    hostOffline: Boolean,
    loaded: Boolean,
    options: List<SubagentRoutingModelOption>,
    saving: Boolean,
    error: String?,
    expanded: Boolean,
    onToggleExpanded: () -> Unit,
    onSelectDefaultSubagent: (String?) -> Unit,
    onSelectFastModel: (String?) -> Unit,
    onSelectStrongModel: (String?) -> Unit,
    onSelectDefaultImageModel: (String?) -> Unit = {},
    onSelectDefaultVideoModel: (String?) -> Unit = {},
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val normalized = config.normalized()
    val summary = if (hostOffline) {
        stringResource(R.string.host_status_offline)
    } else if (!loaded) {
        if (error.isNullOrBlank()) stringResource(R.string.models_loading) else stringResource(R.string.common_retry)
    } else if (normalized.hasAnyConfigured) {
        stringResource(R.string.models_subagent_routing_configured_summary, normalized.configuredCount)
    } else {
        stringResource(R.string.models_subagent_routing_auto_summary)
    }

    NolaGroup(modifier = modifier.testTag(MODEL_SUBAGENT_ROUTING_CARD_TEST_TAG)) {
        Row(
            Modifier.fillMaxWidth().testTag(MODEL_SUBAGENT_ROUTING_TOGGLE_TEST_TAG)
                .clickable(role = Role.Button, onClickLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand), onClick = onToggleExpanded)
                .heightIn(min = NolaSize.rowStandard).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.models_subagent_routing_title), style = MaterialTheme.typography.bodyMedium)
                Text("$owner · $summary", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            NolaDisclosureChevron(expanded)
        }
        AnimatedVisibility(
            visible = expanded,
            enter = nolaDisclosureEnter(),
            exit = nolaDisclosureExit(),
        ) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.lg),
                verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
            ) {
                if (saving || (!loaded && error.isNullOrBlank())) {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
                if (!error.isNullOrBlank()) {
                    Surface(
                        shape = RoundedCornerShape(NolaRadius.md),
                        color = MaterialTheme.colorScheme.errorContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.35f)),
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag(MODEL_SUBAGENT_ROUTING_ERROR_TEST_TAG),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = NolaSpacing.md, vertical = NolaSpacing.sm),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                        ) {
                            Text(
                                text = error,
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onErrorContainer,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                onClick = onRetry,
                                enabled = !saving,
                                colors = ButtonDefaults.textButtonColors(
                                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                ),
                                modifier = Modifier
                                    .heightIn(min = 48.dp)
                                    .testTag(MODEL_SUBAGENT_ROUTING_RETRY_TEST_TAG),
                            ) {
                                Text(text = stringResource(R.string.common_retry))
                            }
                        }
                    }
                }
                if (!loaded) return@Column
                Text(
                    text = stringResource(R.string.models_subagent_routing_subtitle),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.fillMaxWidth(),
                )
                SubagentRoutingSlotSelector(
                    label = stringResource(R.string.models_subagent_routing_default_label),
                    hint = stringResource(R.string.models_subagent_routing_default_hint),
                    selectedValue = normalized.defaultSubagentModel,
                    options = options,
                    enabled = !saving,
                    testTag = MODEL_SUBAGENT_ROUTING_DEFAULT_TEST_TAG,
                    onSelect = onSelectDefaultSubagent,
                )
                SubagentRoutingSlotSelector(
                    label = stringResource(R.string.models_subagent_routing_fast_label),
                    hint = stringResource(R.string.models_subagent_routing_fast_hint),
                    selectedValue = normalized.fastModel,
                    options = options,
                    enabled = !saving,
                    testTag = MODEL_SUBAGENT_ROUTING_FAST_TEST_TAG,
                    onSelect = onSelectFastModel,
                )
                SubagentRoutingSlotSelector(
                    label = stringResource(R.string.models_subagent_routing_strong_label),
                    hint = stringResource(R.string.models_subagent_routing_strong_hint),
                    selectedValue = normalized.strongModel,
                    options = options,
                    enabled = !saving,
                    testTag = MODEL_SUBAGENT_ROUTING_STRONG_TEST_TAG,
                    onSelect = onSelectStrongModel,
                )
                SubagentRoutingSlotSelector(
                    label = stringResource(R.string.models_subagent_routing_image_label),
                    hint = stringResource(R.string.models_subagent_routing_image_hint),
                    selectedValue = normalized.defaultImageModel,
                    options = options,
                    enabled = !saving,
                    testTag = MODEL_SUBAGENT_ROUTING_IMAGE_TEST_TAG,
                    onSelect = onSelectDefaultImageModel,
                )
                SubagentRoutingSlotSelector(
                    label = stringResource(R.string.models_subagent_routing_video_label),
                    hint = stringResource(R.string.models_subagent_routing_video_hint),
                    selectedValue = normalized.defaultVideoModel,
                    options = options,
                    enabled = !saving,
                    testTag = MODEL_SUBAGENT_ROUTING_VIDEO_TEST_TAG,
                    onSelect = onSelectDefaultVideoModel,
                )
            }
        }
    }
}

@Composable
private fun SubagentRoutingSlotSelector(
    label: String,
    hint: String,
    selectedValue: String?,
    options: List<SubagentRoutingModelOption>,
    enabled: Boolean,
    testTag: String,
    onSelect: (String?) -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    val autoLabel = stringResource(R.string.models_subagent_routing_auto_option)
    val unknownSavedValue = remember(selectedValue, options) {
        selectedValue?.takeIf { saved -> options.none { it.value == saved } }
    }
    val preservedCustomLabel = unknownSavedValue?.let {
        stringResource(R.string.models_subagent_routing_custom, it)
    }
    val preservedCustomOption = remember(unknownSavedValue, preservedCustomLabel) {
        if (unknownSavedValue != null && preservedCustomLabel != null) {
            SubagentRoutingModelOption(value = unknownSavedValue, label = preservedCustomLabel)
        } else {
            null
        }
    }
    val displayValue = when {
        selectedValue == null -> autoLabel
        else -> options.firstOrNull { it.value == selectedValue }?.label
            ?: preservedCustomLabel
            ?: selectedValue
    }

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.Medium,
            color = MaterialTheme.colorScheme.onSurface,
        )
        Text(
            text = hint,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
        )
        Box(modifier = Modifier.fillMaxWidth()) {
            NolaDropdownBar(
                value = displayValue,
                expanded = menuExpanded,
                onClick = { menuExpanded = true },
                enabled = enabled,
                modifier = Modifier.fillMaxWidth().testTag(testTag),
            )
            DropdownMenu(
                expanded = menuExpanded,
                onDismissRequest = { menuExpanded = false },
            ) {
                DropdownMenuItem(
                    text = {
                        Text(
                            text = autoLabel,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    trailingIcon = if (selectedValue == null) {
                        {
                            Icon(
                                imageVector = NolaIcons.Check,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    } else {
                        null
                    },
                    onClick = {
                        menuExpanded = false
                        onSelect(null)
                    },
                )
                if (preservedCustomOption != null) {
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = preservedCustomOption.label,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        trailingIcon = {
                            Icon(
                                imageVector = NolaIcons.Check,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(18.dp),
                            )
                        },
                        onClick = {
                            menuExpanded = false
                            onSelect(preservedCustomOption.value)
                        },
                    )
                }
                options.forEach { option ->
                    val isSelected = selectedValue == option.value
                    DropdownMenuItem(
                        text = {
                            Text(
                                text = option.label,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                        trailingIcon = if (isSelected) {
                            {
                                Icon(
                                    imageVector = NolaIcons.Check,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        } else {
                            null
                        },
                        onClick = {
                            menuExpanded = false
                            onSelect(option.value)
                        },
                    )
                }
            }
        }
    }
}
