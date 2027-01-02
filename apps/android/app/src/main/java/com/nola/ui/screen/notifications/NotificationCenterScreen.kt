package com.nola.ui.screen.notifications

import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import com.nola.data.local.OnCoreChange
import com.nola.ui.components.*
import androidx.compose.foundation.background
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import com.nola.R
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NotificationCenterScreen(
    onBack: () -> Unit = {},
    viewModel: NotificationCenterViewModel = hiltViewModel(),
) {
    BackHandler(onBack = onBack)
    OnCoreChange("notifications") { viewModel.follow() }
    val uiState by viewModel.uiState.collectAsState()
    val prefs = uiState.prefs

    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background), horizontalAlignment = Alignment.CenterHorizontally) {
        NolaTopAppBar(stringResource(R.string.notifications_title), Modifier.widthIn(max = 720.dp), onBack = onBack) {
            if (uiState.isLoading) CircularProgressIndicator(Modifier.padding(end = NolaSpacing.md).size(18.dp), strokeWidth = 2.dp)
        }
        NolaPage(topPadding = 0.dp) {
            if (uiState.hasError) Row(Modifier.padding(start = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(if (uiState.hasLoaded) R.string.chat_save_failed else R.string.settings_load_failed), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                if (!uiState.hasLoaded) TextButton(onClick = viewModel::loadPreferences) { Text(stringResource(R.string.common_retry)) }
            }
            NolaGroup {
                NolaToggleRow(
                    label = stringResource(R.string.notifications_policy_critical_title), detail = stringResource(R.string.notifications_policy_critical_sub), checked = prefs.tiers.critical, enabled = uiState.hasLoaded,
                    onCheckedChange = { checked -> viewModel.patchPreferences(buildJsonObject { put("tiers", buildJsonObject { put("critical", checked) }) }) },
                )
                NolaGroupDivider()
                NolaToggleRow(
                    label = stringResource(R.string.notifications_policy_actionable_title), detail = stringResource(R.string.notifications_policy_actionable_sub), checked = prefs.tiers.actionable, enabled = uiState.hasLoaded,
                    onCheckedChange = { checked -> viewModel.patchPreferences(buildJsonObject { put("tiers", buildJsonObject { put("actionable", checked) }) }) },
                )
                NolaGroupDivider()
                NolaToggleRow(
                    label = stringResource(R.string.notifications_policy_digest_title), detail = stringResource(R.string.notifications_policy_digest_sub), checked = prefs.tiers.digest, enabled = uiState.hasLoaded,
                    onCheckedChange = { checked -> viewModel.patchPreferences(buildJsonObject { put("tiers", buildJsonObject { put("digest", checked) }) }) },
                )
            }
            Text(stringResource(R.string.notifications_policy_hint), Modifier.padding(horizontal = NolaSpacing.xs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            NolaGroup {
                NolaToggleRow(
                    label = stringResource(R.string.notifications_policy_quiet_hours_title), detail = "${"%02d".format(prefs.quiet_hours.start_hour)}:00 – ${"%02d".format(prefs.quiet_hours.end_hour)}:00 · ${stringResource(R.string.notifications_policy_quiet_hours_sub)}", checked = prefs.quiet_hours.enabled, enabled = uiState.hasLoaded,
                    onCheckedChange = { checked -> viewModel.patchPreferences(buildJsonObject { put("quiet_hours", buildJsonObject { put("enabled", checked) }) }) },
                )
                NolaGroupDivider()
                PolicyValueRow(stringResource(R.string.notifications_policy_cooldown_label), stringResource(R.string.notifications_cooldown_seconds, prefs.cooldown_secs))
                NolaGroupDivider()
                PolicyValueRow(stringResource(R.string.notifications_policy_rate_limit_label), stringResource(R.string.notifications_rate_limit_per_minute, prefs.max_alerts_per_minute))
            }
        }
    }
}

@Composable
private fun PolicyValueRow(label: String, value: String) = Row(
    Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg), verticalAlignment = Alignment.CenterVertically,
) {
    Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
    Text(value, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
