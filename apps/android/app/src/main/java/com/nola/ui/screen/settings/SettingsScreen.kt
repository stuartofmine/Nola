package com.nola.ui.screen.settings

import com.nola.ui.components.NolaRootPageTitle
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.ClipboardManager
import android.net.Uri
import android.provider.Settings
import android.text.format.Formatter
import android.widget.Toast
import androidx.activity.compose.BackHandler
import android.app.LocaleManager
import android.os.Build
import android.os.LocaleList
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Language
import androidx.compose.material3.FilterChip
import androidx.compose.runtime.LaunchedEffect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.widthIn
import com.nola.ui.components.nolaPageGutter
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer
import com.nola.data.local.datastore.AppearancePreference
import com.nola.ui.components.NolaIconButton
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CalendarMonth
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Dataset
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.FileUpload
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.core.app.NotificationManagerCompat
import com.nola.R
import com.nola.ui.theme.nolaSurface
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaIconBadge
import com.nola.ui.components.NolaPage
import com.nola.ui.components.NolaSectionTitle
import com.nola.ui.components.NolaSpacing
import com.nola.ui.screen.notifications.NotificationCenterScreen
import com.nola.ui.screen.scheduled.ScheduledActionsScreen
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    onOpenDataSources: () -> Unit = {},
    onOpenModels: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onOpenConversation: ((String) -> Unit)? = null,
    onOpenChat: () -> Unit = {}
) {
    var activeScreen by rememberSaveable { mutableStateOf<String?>(null) }
    val detailState = rememberSaveable { mutableStateOf<String?>(null) }
    val pageState = rememberSaveableStateHolder()

    BackHandler(enabled = activeScreen != null) {
        activeScreen = null
    }

    val reduceMotion = com.nola.ui.components.rememberReduceMotionEnabled()
    AnimatedContent(
        targetState = activeScreen,
        transitionSpec = {
            fadeIn(com.nola.ui.components.nolaTween(com.nola.ui.components.NolaMotion.controlState, reduceMotion)) togetherWith
                fadeOut(com.nola.ui.components.nolaTween(com.nola.ui.components.NolaMotion.fast, reduceMotion))
        },
        label = "settings-active-screen",
    ) { screen ->
        when (screen) {
            "notifications" -> NotificationCenterScreen(onBack = { activeScreen = null })
            "scheduled" -> ScheduledActionsScreen(
                onBack = { activeScreen = null },
                onOpenConversation = onOpenConversation,
                onCreateInChat = onOpenChat
            )
            else -> pageState.SaveableStateProvider("settings-main") { SettingsMain(
                detailState = detailState,
                onNotifications = { activeScreen = "notifications" },
                onScheduledActions = { activeScreen = "scheduled" },
                onOpenDataSources = onOpenDataSources,
                onOpenModels = onOpenModels,
                onOpenIntelligence = onOpenIntelligence,
                onOpenExperts = onOpenExperts
            ) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsMain(
    onNotifications: () -> Unit = {},
    onScheduledActions: () -> Unit = {},
    onOpenDataSources: () -> Unit = {},
    onOpenModels: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    viewModel: SettingsViewModel = hiltViewModel(),
    detailState: androidx.compose.runtime.MutableState<String?> = rememberSaveable { mutableStateOf<String?>(null) }
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val appearance by viewModel.appearance.collectAsStateWithLifecycle(initialValue = AppearancePreference.System)
    SettingsContent(
        state = state,
        appearance = appearance,
        onAppearanceChange = viewModel::setAppearance,
        onRefresh = viewModel::refresh,
        onClearAllData = viewModel::clearAllData,
        onCreateExportArchive = viewModel::createExportArchive,
        onStartExportArchive = viewModel::startExportArchive,
        onConsumeExportResult = viewModel::consumeExportResult,
        onNotifications = onNotifications,
        onScheduledActions = onScheduledActions,
        onOpenDataSources = onOpenDataSources,
        onOpenModels = onOpenModels,
        onOpenIntelligence = onOpenIntelligence,
        onOpenExperts = onOpenExperts,
        detailState = detailState,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsContent(
    state: SettingsUiState,
    appearance: AppearancePreference,
    onAppearanceChange: (AppearancePreference) -> Unit,
    onRefresh: () -> Unit,
    onClearAllData: () -> Boolean = { false },
    onCreateExportArchive: suspend () -> java.io.File = { error("Export unavailable") },
    onStartExportArchive: (() -> Unit)? = null,
    onConsumeExportResult: () -> Unit = {},
    onNotifications: () -> Unit = {},
    onScheduledActions: () -> Unit = {},
    onOpenDataSources: () -> Unit = {},
    onOpenModels: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    detailState: androidx.compose.runtime.MutableState<String?> = rememberSaveable { mutableStateOf<String?>(null) }
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var showDeleteDialog by rememberSaveable { mutableStateOf(false) }
    var showExportDialog by rememberSaveable { mutableStateOf(false) }
    var detailSection by detailState
    BackHandler(enabled = detailSection != null) { detailSection = null }
    var isClearingData by remember { mutableStateOf(false) }
    var clearError by remember { mutableStateOf(false) }
    var localExportingData by remember { mutableStateOf(false) }
    val isExportingData = state.isExportingData || localExportingData
    var operationMessage by rememberSaveable { mutableStateOf<String?>(null) }
    var operationFailed by rememberSaveable { mutableStateOf(false) }

    fun shareExportArchive(exportFile: java.io.File) {
        runCatching {
            val uri = androidx.core.content.FileProvider.getUriForFile(
                context, "${context.packageName}.fileprovider", exportFile
            )
            val shareIntent = Intent(Intent.ACTION_SEND).apply {
                type = "application/zip"
                putExtra(Intent.EXTRA_STREAM, uri)
                clipData = ClipData.newRawUri("", uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(Intent.createChooser(shareIntent, context.getString(R.string.settings_export_data)))
        }.onSuccess {
            operationFailed = false
            operationMessage = context.getString(R.string.settings_export_ready)
        }.onFailure { error ->
            val failureText = context.getString(R.string.settings_export_failed, error.message ?: "")
            operationFailed = true
            operationMessage = failureText
            Toast.makeText(context, failureText, Toast.LENGTH_SHORT).show()
        }
    }

    androidx.compose.runtime.LaunchedEffect(state.exportedArchiveFile, state.exportErrorMessage) {
        val exportFile = state.exportedArchiveFile
        val exportError = state.exportErrorMessage
        if (exportFile != null) {
            onConsumeExportResult()
            shareExportArchive(exportFile)
        } else if (exportError != null) {
            onConsumeExportResult()
            operationFailed = true
            operationMessage = context.getString(R.string.settings_export_failed, exportError)
        }
    }
    var notificationsAllowed by remember { mutableStateOf(NotificationManagerCompat.from(context).areNotificationsEnabled()) }
    val lifecycleOwner = LocalLifecycleOwner.current

    DisposableEffect(lifecycleOwner, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                notificationsAllowed = NotificationManagerCompat.from(context).areNotificationsEnabled()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val sizeStr = when (val dataSize = state.localDataSizeBytes) {
        null -> stringResource(R.string.settings_size_calculating)
        else -> Formatter.formatFileSize(context, dataSize)
    }

    // Delete confirmation dialog
    if (showDeleteDialog) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { if (!isClearingData) showDeleteDialog = false },
            title = { Text(stringResource(R.string.settings_clear_all_data)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                    Text(stringResource(R.string.settings_clear_all_data_message))
                    if (clearError) Text(stringResource(R.string.settings_clear_failed),
                        color = MaterialTheme.colorScheme.error)
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        isClearingData = true
                        clearError = false
                        val accepted = try {
                            onClearAllData()
                        } catch (_: SecurityException) {
                            false
                        }
                        if (!accepted) {
                            clearError = true
                            isClearingData = false
                        }
                    },
                    enabled = !isClearingData,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    if (isClearingData) {
                        CircularProgressIndicator(
                            Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = com.nola.ui.components.NolaDialogTokens.destructiveContentColor
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.settings_clearing_data))
                    } else {
                        Text(stringResource(R.string.settings_delete_all))
                    }
                }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteDialog = false }, enabled = !isClearingData) { Text(stringResource(R.string.common_cancel)) }
            }
        )
    }

    if (showExportDialog) {
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { showExportDialog = false },
            title = { Text(stringResource(R.string.settings_export_confirm_title)) },
            text = { Text(stringResource(R.string.settings_export_confirm_message)) },
            confirmButton = {
                Button(
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                    onClick = {
                        showExportDialog = false
                        if (onStartExportArchive != null) {
                            onStartExportArchive()
                        } else {
                            localExportingData = true
                            scope.launch {
                                try {
                                    val exportFile = onCreateExportArchive()
                                    shareExportArchive(exportFile)
                                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                    throw cancelled
                                } catch (e: Exception) {
                                    operationFailed = true
                                    operationMessage = context.getString(R.string.settings_export_failed, e.message ?: "")
                                } finally {
                                    localExportingData = false
                                }
                            }
                        }
                    }
                ) { Text(stringResource(R.string.settings_export_confirm_action)) }
            },
            dismissButton = {
                TextButton(onClick = { showExportDialog = false }) { Text(stringResource(R.string.common_cancel)) }
            }
        )
    }

    val reduceMotion = com.nola.ui.components.rememberReduceMotionEnabled()
    val settingsScrollOffsets = rememberSaveable(
        saver = androidx.compose.runtime.saveable.mapSaver(
            save = { map -> map.toMap() },
            restore = { restored -> restored.mapValues { (_, v) -> v as Int }.toMutableMap() },
        )
    ) { mutableMapOf<String, Int>() }
    AnimatedContent(
        targetState = detailSection,
        transitionSpec = {
            fadeIn(tween(if (reduceMotion) 0 else com.nola.ui.components.NolaMotion.controlState)) togetherWith
                fadeOut(tween(if (reduceMotion) 0 else com.nola.ui.components.NolaMotion.fast))
        },
        label = "settings-detail-section"
    ) { activeDetail ->
    SettingsPage(activeDetail, settingsScrollOffsets, onBack = { detailSection = null }) {
        if (state.loadFailed) {
            NolaCard(plain = true) {
                Text(
                    stringResource(R.string.settings_load_failed),
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.error
                )
                Text(
                    stringResource(R.string.settings_load_failed_detail),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Button(
                    onClick = onRefresh,
                    enabled = !state.isLoading,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = !state.isLoading),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.common_retry))
                }
            }
        }

        operationMessage?.let { message ->
            SettingsFeedbackCard(
                message = message,
                isError = operationFailed,
                onDismiss = { operationMessage = null }
            )
        }

        if (activeDetail == null) {
            NolaRootPageTitle(stringResource(R.string.settings_title))
            MobileSettingsGroup(R.string.settings_group_preferences) {
                IMSettingsRow(R.drawable.nola_settings, R.string.settings_general) { detailSection = "general" }
            }
            MobileSettingsGroup(R.string.settings_group_connections) {
                IMSettingsRow(R.drawable.nola_models, R.string.models_title, onOpenModels)
                HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 60.dp))
                IMSettingsRow(R.drawable.nola_person, R.string.chat_experts, onOpenExperts)
                HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 60.dp))
                IMSettingsRow(R.drawable.nola_execution, R.string.settings_capabilities, onOpenIntelligence)
            }
            MobileSettingsGroup(R.string.settings_group_security) {
                IMSettingsRow(Icons.Outlined.Shield, R.string.settings_privacy) { detailSection = "privacy" }
            }
            MobileSettingsGroup(R.string.settings_automation) {
                IMSettingsRow(R.drawable.nola_calendar, R.string.scheduled_title, onScheduledActions)
            }
            return@SettingsPage
        }

        if (activeDetail == "general" || activeDetail == "appearance") {
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.appearance_title))
            AppearanceChoices(appearance, onAppearanceChange)
        }

        }

        if (activeDetail == "general") {
            SettingsLanguageCard()
            SettingsNotificationsCard(onNotifications, { openNotificationSettings(context) }, notificationsAllowed)
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.settings_about))
            val versionName = remember(context) {
                runCatching {
                    context.packageManager.getPackageInfo(context.packageName, 0).versionName
                }.getOrNull().orEmpty().ifBlank { "—" }
            }
            SettingsInfoRow(stringResource(R.string.settings_version), versionName)
            SoftwareUpdateControls()
            var showLogsDialog by rememberSaveable { mutableStateOf(false) }
            SettingsNavRow(
                label = stringResource(R.string.settings_diagnostic_logs),
                icon = Icons.Filled.Description,
                onClick = { showLogsDialog = true },
            )
            if (showLogsDialog) {
                DiagnosticLogsDialog(onDismiss = { showLogsDialog = false })
            }
            SettingsCopyRow(
                label = stringResource(R.string.settings_client_uuid),
                value = state.clientUuid.ifBlank { stringResource(R.string.settings_generating) },
                enabled = state.clientUuid.isNotBlank()
            ) {
                if (state.clientUuid.isNotBlank()) {
                    val clipboard = context.getSystemService(ClipboardManager::class.java)
                    if (clipboard != null) {
                        clipboard.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.settings_client_uuid), state.clientUuid))
                        Toast.makeText(context, context.getString(R.string.settings_client_uuid_copied), Toast.LENGTH_SHORT).show()
                    }
                }
            }
        }
        }

        if (activeDetail == "privacy") {
        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.settings_data_management))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .padding(vertical = NolaSpacing.sm),
                verticalAlignment = Alignment.CenterVertically
            ) {
                NolaIconBadge(icon = Icons.Filled.Storage, size = 28.dp)
                Spacer(Modifier.width(NolaSpacing.sm))
                Column(modifier = Modifier.weight(1f)) {
                    Text(stringResource(R.string.settings_local_data_size), style = MaterialTheme.typography.bodyMedium)
                    Text(sizeStr, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
            SettingsNavRow(
                label = stringResource(R.string.settings_export_data),
                description = if (isExportingData) stringResource(R.string.settings_exporting_data) else null,
                icon = Icons.Filled.FileUpload,
                isBusy = isExportingData,
                enabled = !isExportingData && !isClearingData,
                onClick = { showExportDialog = true }
            )
        }

        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.settings_privacy))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 52.dp)
                    .padding(top = NolaSpacing.xs, bottom = NolaSpacing.sm),
                verticalAlignment = Alignment.CenterVertically
            ) {
                NolaIconBadge(icon = Icons.Filled.Shield, size = 28.dp)
                Spacer(Modifier.width(NolaSpacing.sm))
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        stringResource(R.string.settings_privacy_desc),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }
        }


        NolaCard(plain = true) {
            NolaSectionTitle(title = stringResource(R.string.settings_reset))
            Text(
                stringResource(R.string.settings_reset_detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(bottom = NolaSpacing.xs)
            )
            SettingsActionRow(
                label = stringResource(R.string.settings_clear_all_data),
                icon = Icons.Filled.Delete,
                tint = NolaColors.danger,
                isBusy = isClearingData,
                enabled = !isExportingData && !isClearingData
            ) { clearError = false; showDeleteDialog = true }
        }
        }
    }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SettingsLanguageCard() {
    val context = LocalContext.current
    val systemLabel = stringResource(R.string.settings_language_system)
    val options = remember(systemLabel) {
        listOf(
            "" to systemLabel,
            "zh-Hans" to "简体中文",
            "zh-Hant" to "繁體中文",
            "en" to "English",
            "ja" to "日本語",
            "ko" to "한국어",
            "de" to "Deutsch",
            "es" to "Español",
            "fr" to "Français",
            "ru" to "Русский",
        )
    }
    val lifecycleOwner = LocalLifecycleOwner.current
    var selectedTag by remember {
        mutableStateOf(currentAppLanguageTag(context))
    }
    DisposableEffect(lifecycleOwner, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                selectedTag = currentAppLanguageTag(context)
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }
    NolaCard(plain = true) {
        NolaSectionTitle(icon = Icons.Filled.Language, title = stringResource(R.string.settings_language))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                options.forEach { (tag, label) ->
                    val isSelected = if (tag.isEmpty()) selectedTag.isBlank()
                        else selectedTag.equals(tag, ignoreCase = true) || selectedTag.startsWith("$tag-", ignoreCase = true)
                    FilterChip(
                        selected = isSelected,
                        onClick = {
                            selectedTag = tag
                            val mgr = context.getSystemService(LocaleManager::class.java)
                            mgr?.applicationLocales = if (tag.isEmpty()) LocaleList.getEmptyLocaleList()
                                else LocaleList.forLanguageTags(tag)
                        },
                        shape = CircleShape,
                        colors = com.nola.ui.components.nolaChoiceChipColors(),
                        border = com.nola.ui.components.nolaChoiceChipBorder(selected = isSelected),
                        label = { Text(label, maxLines = 1) },
                    )
                }
            }
        } else {
            SettingsNavRow(
                label = stringResource(R.string.settings_system_language),
                icon = Icons.Filled.Language,
                onClick = {
                    runCatching {
                        context.startActivity(Intent(Settings.ACTION_LOCALE_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                    }.onFailure {
                        Toast.makeText(
                            context,
                            context.getString(R.string.settings_system_language_failed),
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                },
            )
        }
    }
}

private fun currentAppLanguageTag(context: Context): String {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        context.getSystemService(LocaleManager::class.java)
            ?.applicationLocales
            ?.toLanguageTags()
            .orEmpty()
            .substringBefore(",")
    } else {
        ""
    }
}

@Composable
private fun DiagnosticLogsDialog(onDismiss: () -> Unit) {
    val context = LocalContext.current
    var logText by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        try {
            logText = withContext(Dispatchers.IO) { readRecentDiagnosticLogs(context) }
        } catch (error: java.io.IOException) {
            failure = error.localizedMessage ?: context.getString(R.string.common_error)
        } catch (error: SecurityException) {
            failure = error.localizedMessage ?: context.getString(R.string.common_error)
        }
    }
    com.nola.ui.components.NolaAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.settings_diagnostic_logs)) },
        text = {
            Box(Modifier.fillMaxWidth().heightIn(min = 120.dp, max = 380.dp)) {
                val content = logText
                when {
                    failure != null -> Text(failure.orEmpty(), color = MaterialTheme.colorScheme.error)
                    content == null -> CircularProgressIndicator(Modifier.align(Alignment.Center).size(24.dp))
                    content.isBlank() -> Text(
                        stringResource(R.string.settings_diagnostic_logs_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    else -> Text(
                        text = content,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !logText.isNullOrBlank(),
                onClick = {
                    val clipboard = context.getSystemService(ClipboardManager::class.java)
                    if (clipboard != null && !logText.isNullOrBlank()) {
                        try {
                            clipboard.setPrimaryClip(ClipData.newPlainText("Nola Logs", logText))
                            Toast.makeText(context, R.string.chat_message_copied, Toast.LENGTH_SHORT).show()
                        } catch (error: SecurityException) {
                            Toast.makeText(context, error.localizedMessage ?: context.getString(R.string.common_error), Toast.LENGTH_LONG).show()
                        }
                    }
                },
            ) { Text(stringResource(R.string.chat_message_action_copy)) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_close)) }
        },
    )
}

private fun readRecentDiagnosticLogs(context: Context): String {
    val logDir = java.io.File(context.filesDir, "logs")
    if (logDir.isDirectory) {
        val newest = logDir.listFiles()
            ?.filter { it.isFile }
            ?.maxByOrNull { it.lastModified() }
        if (newest != null) {
            val lines = runCatching { newest.readLines() }.getOrDefault(emptyList())
            if (lines.isNotEmpty()) {
                return lines.takeLast(120).joinToString("\n")
            }
        }
    }
    return run {
        val pid = android.os.Process.myPid().toString()
        val proc = ProcessBuilder("logcat", "-d", "-t", "120", "--pid=$pid").redirectErrorStream(true).start()
        val out = proc.inputStream.bufferedReader().use { it.readText() }
        if (proc.waitFor() != 0) throw java.io.IOException(out.trim().ifEmpty { context.getString(R.string.common_error) })
        out.trim()
    }
}

@Composable
private fun AppearanceChoices(selected: AppearancePreference, onSelect: (AppearancePreference) -> Unit) {
    val choices = listOf(
        AppearancePreference.System to stringResource(R.string.appearance_system),
        AppearancePreference.Light to stringResource(R.string.appearance_light),
        AppearancePreference.Dark to stringResource(R.string.appearance_dark),
    )
    val style = MaterialTheme.typography.labelLarge
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val isDark = NolaColors.isDark
    val trackShape = CircleShape
    BoxWithConstraints(
        Modifier.fillMaxWidth()
            .background(NolaColors.segmentTrack, trackShape)
            .border(1.dp, NolaColors.glassBorder, trackShape)
            .padding(3.dp).selectableGroup()
    ) {
        val spacing = 2.dp
        val padding = 8.dp
        val segmentWidth = (maxWidth - spacing * (choices.size - 1)) / choices.size
        val fits = choices.all { (_, label) ->
            val labelWidth = measurer.measure(label, style = style, softWrap = false).size.width
            with(density) { labelWidth.toDp() } + padding * 2 <= segmentWidth
        }
        val haptics = com.nola.ui.components.rememberNolaHaptics()
        val option: @Composable (AppearancePreference, String, Modifier) -> Unit = { choice, label, modifier ->
            val isSelected = selected == choice
            Box(modifier.heightIn(min = 48.dp)
                .clip(CircleShape)
                .background(if (isSelected) NolaColors.segmentSelected else Color.Transparent)
                .selectable(selected = isSelected, role = Role.RadioButton, onClick = {
                    if (!isSelected) haptics.selection()
                    onSelect(choice)
                })
                .padding(horizontal = padding, vertical = 4.dp), contentAlignment = Alignment.Center) {
                Text(
                    label,
                    modifier = Modifier.fillMaxWidth(),
                    style = style,
                    color = if (isSelected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        }
        if (fits) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(spacing)) {
                choices.forEach { (choice, label) -> option(choice, label, Modifier.weight(1f)) }
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(spacing)) {
                choices.forEach { (choice, label) -> option(choice, label, Modifier.fillMaxWidth()) }
            }
        }
    }
}

@Composable
private fun SettingsPage(
    section: String?,
    scrollOffsets: MutableMap<String, Int>,
    onBack: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (section != null) SettingsDetailHeader(section, onBack)
        NolaPage(scrollKey = section ?: "root", topPadding = 0.dp, savedScrollOffsets = scrollOffsets,
            content = content)
    }
}

@Composable
private fun SettingsDetailHeader(section: String, onBack: () -> Unit) {
    val title = when (section) {
        "general" -> R.string.settings_general
        "appearance" -> R.string.appearance_title
        "privacy" -> R.string.settings_privacy
        "notifications" -> R.string.notifications_title
        else -> R.string.settings_title
    }
    Row(
        Modifier.widthIn(max = 840.dp).fillMaxWidth().heightIn(min = 56.dp)
            .padding(horizontal = nolaPageGutter()),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        NolaIconButton(label = stringResource(R.string.common_back), onClick = onBack) {
            Icon(painterResource(R.drawable.nola_back), stringResource(R.string.common_back))
        }
        Text(stringResource(title), style = MaterialTheme.typography.titleLarge,
            modifier = Modifier.weight(1f).padding(start = NolaSpacing.xs))
    }
}

@Composable
private fun MobileSettingsGroup(label: Int, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Text(
            stringResource(label).uppercase(),
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold, letterSpacing = 0.5.sp),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(start = 4.dp, bottom = 8.dp)
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .nolaSurface(radius = 14.dp, fill = MaterialTheme.colorScheme.surface)
        ) {
            content()
        }
    }
}

@Composable
private fun IMSettingsRow(icon: Int, label: Int, onClick: () -> Unit) {
    IMSettingsRowContainer(label = label, onClick = onClick) {
        Icon(painterResource(icon), null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
    }
}

@Composable
private fun IMSettingsRow(icon: androidx.compose.ui.graphics.vector.ImageVector, label: Int, onClick: () -> Unit) {
    IMSettingsRowContainer(label = label, onClick = onClick) {
        Icon(icon, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
    }
}

@Composable
private fun IMSettingsRowContainer(label: Int, onClick: () -> Unit, iconContent: @Composable () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Box(
            modifier = Modifier
                .size(34.dp)
                .clip(RoundedCornerShape(8.dp))
                .background(NolaColors.rowFill),
            contentAlignment = Alignment.Center
        ) {
            iconContent()
        }
        Text(stringResource(label), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Icon(
            painterResource(R.drawable.nola_chevron),
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f)
        )
    }
}

@Composable
private fun SettingsConnectionsCard(
    onOpenDataSources: () -> Unit,
    onOpenModels: () -> Unit,
    onOpenIntelligence: () -> Unit
) {
    NolaCard(plain = true) {
        NolaSectionTitle(title = stringResource(R.string.settings_connections))
        SettingsNavRow(
            label = stringResource(R.string.settings_data_sources),
            icon = Icons.Filled.Dataset,
            onClick = onOpenDataSources
        )
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
        SettingsNavRow(
            label = stringResource(R.string.models_title),
            icon = Icons.Filled.Memory,
            onClick = onOpenModels
        )
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
        SettingsNavRow(
            label = stringResource(R.string.settings_capabilities),
            icon = Icons.Filled.Extension,
            onClick = onOpenIntelligence
        )
    }
}

@Composable
private fun SettingsAutomationCard(
    onScheduledActions: () -> Unit
) {
    NolaCard(plain = true) {
        NolaSectionTitle(title = stringResource(R.string.settings_automation))
        SettingsNavRow(
            label = stringResource(R.string.scheduled_title),
            icon = Icons.Filled.CalendarMonth,
            onClick = onScheduledActions
        )
    }
}

internal const val SETTINGS_NOTIFICATION_CENTER_TEST_TAG = "settings_notification_center"
internal const val SETTINGS_NOTIFICATION_PERMISSION_TEST_TAG = "settings_notification_permission"

@Composable
internal fun SettingsNotificationsCard(
    onNotifications: () -> Unit,
    onNotificationSettings: () -> Unit,
    notificationsAllowed: Boolean
) {
    NolaCard(plain = true) {
        NolaSectionTitle(title = stringResource(R.string.notifications_title))
        SettingsNavRow(
            label = stringResource(R.string.notifications_title),
            icon = Icons.Filled.Notifications,
            modifier = Modifier.testTag(SETTINGS_NOTIFICATION_CENTER_TEST_TAG),
            onClick = onNotifications
        )
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
        SettingsNavRow(
            label = stringResource(R.string.settings_notification_permissions),
            description = stringResource(
                if (notificationsAllowed) R.string.settings_notification_permissions_allowed
                else R.string.settings_notification_permissions_blocked
            ),
            icon = if (notificationsAllowed) Icons.Filled.Notifications else Icons.Filled.NotificationsOff,
            modifier = Modifier.testTag(SETTINGS_NOTIFICATION_PERMISSION_TEST_TAG),
            onClick = onNotificationSettings
        )
    }
}

internal fun openNotificationSettings(context: Context) {
    val notificationIntent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
        putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
    }
    runCatching { context.startActivity(notificationIntent) }
        .onFailure {
            runCatching {
                context.startActivity(
                    Intent(
                        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.parse("package:${context.packageName}")
                    )
                )
            }.onFailure { error ->
                Toast.makeText(context, error.localizedMessage ?: context.getString(R.string.common_error), Toast.LENGTH_LONG).show()
            }
        }
}

@Composable
private fun SettingsFeedbackCard(
    message: String,
    isError: Boolean,
    onDismiss: () -> Unit
) {
    val tint = if (isError) MaterialTheme.colorScheme.error else NolaColors.success
    NolaCard(plain = true) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(
                if (isError) Icons.Filled.ErrorOutline else Icons.Filled.CheckCircle,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(20.dp)
            )
            Spacer(Modifier.width(NolaSpacing.sm))
            Text(
                message,
                style = MaterialTheme.typography.bodyMedium,
                color = if (isError) tint else MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.weight(1f)
            )
            IconButton(onClick = onDismiss) {
                Icon(
                    Icons.Filled.Close,
                    contentDescription = stringResource(R.string.common_dismiss),
                    modifier = Modifier.size(18.dp)
                )
            }
        }
    }
}

@Composable
fun SettingsNavRow(
    label: String,
    description: String? = null,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    isBusy: Boolean = false,
    enabled: Boolean = true,
    modifier: Modifier = Modifier,
    onClick: () -> Unit
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, role = Role.Button) { onClick() }
            .heightIn(min = 56.dp)
            .padding(horizontal = NolaSpacing.sm, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically
    ) {
        NolaIconBadge(icon = icon, size = 32.dp)
        Spacer(Modifier.width(NolaSpacing.sm))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                label,
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis
            )
            if (!description.isNullOrBlank()) Text(
                description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis
            )
        }
        if (isBusy) {
            CircularProgressIndicator(Modifier.size(24.dp).padding(3.dp), strokeWidth = 2.dp)
        } else {
            Icon(
                painterResource(R.drawable.nola_chevron),
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@Composable
fun SettingsInfoRow(label: String, value: String) {
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .padding(vertical = NolaSpacing.sm)
    ) {
        if (maxWidth >= 360.dp) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                Text(
                    value,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.End,
                    modifier = Modifier.weight(1f)
                )
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(label, style = MaterialTheme.typography.bodyMedium)
                Text(
                    value,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
fun SettingsCopyRow(label: String, value: String, enabled: Boolean = true, onClick: () -> Unit) {
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, role = Role.Button) { onClick() }
            .heightIn(min = 56.dp)
            .padding(vertical = NolaSpacing.sm)
    ) {
        if (maxWidth >= 360.dp) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                Row(modifier = Modifier.weight(1f), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        value,
                        style = MaterialTheme.typography.bodySmall,
                        color = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        textAlign = TextAlign.End,
                        modifier = Modifier.weight(1f, fill = false)
                    )
                    if (enabled) {
                        Spacer(Modifier.width(6.dp))
                        Icon(Icons.Filled.ContentCopy, contentDescription = null, modifier = Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(label, style = MaterialTheme.typography.bodyMedium)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        value,
                        style = MaterialTheme.typography.bodySmall,
                        color = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    if (enabled) {
                        Spacer(Modifier.width(6.dp))
                        Icon(Icons.Filled.ContentCopy, contentDescription = null, modifier = Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    }
}

@Composable
fun SettingsActionRow(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    tint: androidx.compose.ui.graphics.Color = MaterialTheme.colorScheme.error,
    isBusy: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(enabled = enabled, role = Role.Button) { onClick() }
            .heightIn(min = 56.dp)
            .padding(vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Box(
            modifier = Modifier.size(24.dp),
            contentAlignment = Alignment.Center
        ) {
            if (isBusy) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = tint)
            } else {
                Icon(icon, null, Modifier.size(18.dp), tint = tint)
            }
        }
        Spacer(Modifier.width(NolaSpacing.sm))
        Text(
            label,
            style = MaterialTheme.typography.bodyMedium,
            color = tint,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f)
        )
    }
}
