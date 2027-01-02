package com.nola.ui.screen.notifications

import android.Manifest
import android.app.Activity
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.app.ActivityCompat
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.LifecycleResumeEffect
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.notifications.CoreNotices
import com.nola.ui.components.*
import com.nola.ui.screen.settings.openNotificationSettings
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@Composable
fun NotificationCenterScreen(onBack: () -> Unit = {}, viewModel: NotificationCenterViewModel = hiltViewModel()) {
    BackHandler(onBack = onBack)
    OnCoreChange("notifications") { viewModel.follow() }
    val uiState by viewModel.uiState.collectAsState()
    val prefs = uiState.prefs
    val words = rememberNoticeStrings()
    val context = LocalContext.current
    var allowed by remember { mutableStateOf(CoreNotices.allowed(context)) }
    LifecycleResumeEffect(Unit) { allowed = CoreNotices.allowed(context); onPauseOrDispose {} }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        allowed = CoreNotices.allowed(context)
        // Android no longer shows its question once the person refused twice.
        val final = (context as? Activity)?.let { !ActivityCompat.shouldShowRequestPermissionRationale(it, Manifest.permission.POST_NOTIFICATIONS) } ?: true
        if (!granted && final) openNotificationSettings(context)
    }

    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background), horizontalAlignment = Alignment.CenterHorizontally) {
        NolaTopAppBar(words("title"), Modifier.widthIn(max = 720.dp), onBack = onBack) {
            if (uiState.isLoading) CircularProgressIndicator(Modifier.padding(end = NolaSpacing.md).size(18.dp), strokeWidth = 2.dp)
        }
        NolaPage(topPadding = 0.dp) {
            if (uiState.hasError) Row(Modifier.padding(start = NolaSpacing.xs), verticalAlignment = Alignment.CenterVertically) {
                Text(if (uiState.hasLoaded) words("failed") else stringResource(R.string.settings_load_failed), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                if (!uiState.hasLoaded) TextButton(onClick = viewModel::loadPreferences) { Text(stringResource(R.string.common_retry)) }
            }
            NolaGroup {
                NolaToggleRow(words("device"), allowed, {
                    if (!allowed && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) ask.launch(Manifest.permission.POST_NOTIFICATIONS) else openNotificationSettings(context)
                }, detail = words("deviceHint"))
            }
            NolaGroup(words("when")) {
                listOf(Triple("critical", "needs", prefs.tiers.critical), Triple("actionable", "results", prefs.tiers.actionable), Triple("digest", "finished", prefs.tiers.digest)).forEachIndexed { index, (tier, name, on) ->
                    if (index > 0) NolaGroupDivider()
                    NolaToggleRow(words(name), on, { viewModel.patch("tiers") { put(tier, it) } }, detail = words("${name}Hint"), enabled = uiState.hasLoaded)
                }
            }
            Text(words("listHint"), Modifier.padding(horizontal = NolaSpacing.lg), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            NolaGroup {
                val quiet = prefs.quiet_hours
                NolaToggleRow(words("quiet"), quiet.enabled, { viewModel.patch("quiet_hours") { put("enabled", it) } }, detail = words("quietHint"), enabled = uiState.hasLoaded)
                if (quiet.enabled) listOf(Triple("start_hour", "quietFrom", quiet.start_hour), Triple("end_hour", "quietTo", quiet.end_hour)).forEach { (field, name, hour) ->
                    NolaGroupDivider()
                    NolaChoiceRow(words(name), hour, HOURS, { viewModel.patch("quiet_hours") { put(field, it) } })
                }
            }
        }
    }
}

private val HOURS = (0..23).map { it to "%02d:00".format(it) }
