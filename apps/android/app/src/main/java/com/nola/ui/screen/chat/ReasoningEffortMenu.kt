// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.ui.components.NolaChoiceFilterChip

@Composable internal fun reasoningEffortLabel(value: String): String = when (value) {
    "automatic" -> stringResource(R.string.reasoning_effort_automatic)
    "none" -> stringResource(R.string.reasoning_effort_none)
    "minimal" -> stringResource(R.string.reasoning_effort_minimal)
    "low" -> stringResource(R.string.reasoning_effort_low)
    "medium" -> stringResource(R.string.reasoning_effort_medium)
    "high" -> stringResource(R.string.reasoning_effort_high)
    "xhigh" -> stringResource(R.string.reasoning_effort_xhigh)
    "max" -> stringResource(R.string.reasoning_effort_max)
    "concise" -> stringResource(R.string.models_reasoning_simple)
    "balanced" -> stringResource(R.string.models_reasoning_medium)
    "detailed" -> stringResource(R.string.models_reasoning_complex)
    else -> value.trim().toIntOrNull()?.let { stringResource(R.string.chat_tokens_format, it) } ?: value
}

/** The levels of the current model as one row of choices, inside a menu that is already open. */
@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun ReasoningEffortChoice(efforts: List<String>, preference: String, enabled: Boolean, onSelect: (String) -> Unit) {
    if (efforts.isEmpty()) return
    val choices = remember(efforts, preference) {
        (listOf("automatic") + efforts + listOfNotNull(preference.takeIf { it.isNotBlank() })).distinct()
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).selectableGroup()) {
        Text(stringResource(R.string.reasoning_effort_title), Modifier.padding(horizontal = 4.dp),
            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (effort in choices) NolaChoiceFilterChip(effort == preference, { onSelect(effort) },
                { Text(reasoningEffortLabel(effort), maxLines = 1) }, Modifier.testTag("chat.reasoning.$effort"), enabled)
        }
    }
}
