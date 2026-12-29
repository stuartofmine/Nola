package com.nola.ui.screen.settings

import android.app.LocaleManager
import android.content.*
import android.net.Uri
import android.os.Build
import android.os.LocaleList
import android.provider.Settings
import android.text.format.Formatter
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.FileProvider
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.data.local.datastore.*
import com.nola.ui.components.*
import com.nola.data.local.CorePresentationPolicy
import com.nola.ui.screen.chat.rememberConversationDirectoryPreferences
import com.nola.ui.screen.models.ModelsViewModel
import com.nola.ui.screen.models.SubagentRoutingSection
import com.nola.ui.screen.models.subagentRoutingUsesHost
import com.nola.ui.screen.models.buildSubagentRoutingModelOptions
import com.nola.ui.screen.notifications.NotificationCenterScreen
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaContinuousShape
import com.nola.ui.theme.NolaIcons
import com.nola.util.DiagnosticLevel
import com.nola.util.DiagnosticLog
import java.io.File
import java.io.IOException
import kotlinx.coroutines.*
import kotlinx.serialization.json.JsonObject

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    onDetailChanged: (Boolean) -> Unit = {},
    onOpenDataSources: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onOpenConversation: ((String) -> Unit)? = null,
    onOpenChat: () -> Unit = {},
) {
    var activeScreen by rememberSaveable { mutableStateOf<String?>(null) }
    val detailState = rememberSaveable { mutableStateOf<String?>(null) }
    val pageState = rememberSaveableStateHolder()
    LaunchedEffect(activeScreen, detailState.value) { onDetailChanged(activeScreen != null || detailState.value != null) }
    DisposableEffect(Unit) { onDispose { onDetailChanged(false) } }
    BackHandler(enabled = activeScreen != null) { activeScreen = null }

    AnimatedContent(
        targetState = activeScreen,
        transitionSpec = { fadeIn(nolaTween(NolaMotion.controlState)) togetherWith fadeOut(nolaTween(NolaMotion.fast)) },
        label = "settings-active-screen",
    ) { screen ->
        when (screen) {
            "notifications" -> NotificationCenterScreen(onBack = { activeScreen = null })
            else -> pageState.SaveableStateProvider("settings-main") {
                SettingsMain(
                    onNotifications = { activeScreen = "notifications" }, onOpenDataSources = onOpenDataSources,
                    onOpenIntelligence = onOpenIntelligence,
                    onOpenExperts = onOpenExperts, onOpenConversation = onOpenConversation, detailState = detailState,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsMain(
    onNotifications: () -> Unit = {},
    onOpenDataSources: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onOpenConversation: ((String) -> Unit)? = null,
    viewModel: SettingsViewModel = hiltViewModel(),
    detailState: MutableState<String?> = rememberSaveable { mutableStateOf<String?>(null) },
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val appearance by viewModel.appearance.collectAsStateWithLifecycle(AppearancePreference.System)
    val readingFont by viewModel.readingFont.collectAsStateWithLifecycle(ReadingFontPreference.System)
    OnCoreChange("agents", "models") { viewModel.refreshLoadedBots() }
    OnCoreChange("permissions") { viewModel.refreshSecurityPolicy() }
    val uiFont by viewModel.uiFont.collectAsStateWithLifecycle(ReadingFontPreference.System)
    val fontScale by viewModel.fontScale.collectAsStateWithLifecycle(FontScalePreference.Standard)
    SettingsContent(
        state = state, appearance = appearance, onAppearanceChange = viewModel::setAppearance,
        readingFont = readingFont, onReadingFontChange = viewModel::setReadingFont,
        uiFont = uiFont, onUiFontChange = viewModel::setUiFont,
        fontScale = fontScale, onSelectFontScale = viewModel::setFontScale,
        onRefresh = viewModel::refresh, onClearAllData = viewModel::clearAllData,
        onCreateExportArchive = viewModel::createExportArchive, onStartExportArchive = viewModel::startExportArchive,
        onConsumeExportResult = viewModel::consumeExportResult, onNotifications = onNotifications,
        onOpenDataSources = onOpenDataSources,
        onOpenIntelligence = onOpenIntelligence, onOpenExperts = onOpenExperts,
        onLoadBots = viewModel::loadBots,
        onStartBotConversation = { record -> viewModel.startBotConversation(record) { convId -> onOpenConversation?.invoke(convId) } },
        onLoadSecurityPolicy = viewModel::loadSecurityPolicy, onPatchSecurityPolicy = viewModel::patchSecurityPolicy,
        onRevokeSecurityPolicyRule = viewModel::revokeSecurityPolicyRule, onRefreshSecurityPolicy = viewModel::refreshSecurityPolicy,
        onApplySecurityPolicyPatch = viewModel::applySecurityPolicyPatch, onApplySecurityPolicyPrefixEdit = viewModel::applySecurityPolicyPrefixEdit,
        onApplyRevokeSecurityPolicyRule = viewModel::applyRevokeSecurityPolicyRule, detailState = detailState,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsContent(
    state: SettingsUiState,
    appearance: AppearancePreference,
    onAppearanceChange: (AppearancePreference) -> Unit,
    readingFont: ReadingFontPreference = ReadingFontPreference.System,
    onReadingFontChange: (ReadingFontPreference) -> Unit = {},
    uiFont: ReadingFontPreference = ReadingFontPreference.System,
    onUiFontChange: (ReadingFontPreference) -> Unit = {},
    fontScale: FontScalePreference = FontScalePreference.Standard,
    onSelectFontScale: (FontScalePreference) -> Unit = {},
    onRefresh: () -> Unit,
    onClearAllData: () -> Boolean = { false },
    onCreateExportArchive: suspend () -> File = { error("Export unavailable") },
    onStartExportArchive: (() -> Unit)? = null,
    onConsumeExportResult: () -> Unit = {},
    onNotifications: () -> Unit = {},
    onOpenDataSources: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onLoadBots: () -> Unit = {},
    onStartBotConversation: (MobileBotRecord) -> Unit = {},
    onLoadSecurityPolicy: suspend () -> Result<AndroidSecurityPolicyState> = { Result.success(AndroidSecurityPolicyState.localFallback()) },
    onPatchSecurityPolicy: suspend (JsonObject) -> Result<AndroidSecurityPolicyState> = { Result.failure(UnsupportedOperationException("Offline")) },
    onRevokeSecurityPolicyRule: suspend (String?) -> Result<AndroidSecurityPolicyState> = { Result.failure(UnsupportedOperationException("Offline")) },
    onRefreshSecurityPolicy: (() -> Unit)? = null,
    onApplySecurityPolicyPatch: ((JsonObject) -> Unit)? = null,
    onApplySecurityPolicyPrefixEdit: (((List<String>) -> List<String>) -> Unit)? = null,
    onApplyRevokeSecurityPolicyRule: ((String?) -> Unit)? = null,
    detailState: MutableState<String?> = rememberSaveable { mutableStateOf<String?>(null) },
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

    fun shareExportArchive(exportFile: File) {
        runCatching {
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", exportFile)
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = "application/zip"; putExtra(Intent.EXTRA_STREAM, uri); clipData = ClipData.newRawUri("", uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            context.startActivity(Intent.createChooser(intent, context.getString(R.string.settings_export_data)))
        }.onSuccess {
            operationFailed = false; operationMessage = context.getString(R.string.settings_export_ready)
        }.onFailure { error ->
            val msg = context.getString(R.string.settings_export_failed, error.message ?: "")
            operationFailed = true; operationMessage = msg; Toast.makeText(context, msg, Toast.LENGTH_SHORT).show()
        }
    }

    LaunchedEffect(state.exportedArchiveFile, state.exportErrorMessage) {
        state.exportedArchiveFile?.let { onConsumeExportResult(); shareExportArchive(it) }
            ?: state.exportErrorMessage?.let { onConsumeExportResult(); operationFailed = true; operationMessage = context.getString(R.string.settings_export_failed, it) }
    }
    var notificationsAllowed by remember { mutableStateOf(NotificationManagerCompat.from(context).areNotificationsEnabled()) }
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) notificationsAllowed = NotificationManagerCompat.from(context).areNotificationsEnabled()
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    val sizeStr = state.localDataSizeBytes?.let { Formatter.formatFileSize(context, it) } ?: stringResource(R.string.settings_size_calculating)

    if (showDeleteDialog) {
        NolaAlertDialog(
            onDismissRequest = { if (!isClearingData) showDeleteDialog = false },
            title = { Text(stringResource(R.string.settings_clear_all_data)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                    Text(stringResource(R.string.settings_clear_all_data_message))
                    if (clearError) Text(stringResource(R.string.settings_clear_failed), color = MaterialTheme.colorScheme.error)
                }
            },
            confirmButton = {
                NolaActionButton(
                    onClick = {
                        isClearingData = true; clearError = false
                        if (!runCatching { onClearAllData() }.getOrDefault(false)) { clearError = true; isClearingData = false }
                    },
                    enabled = !isClearingData, destructive = true, modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    if (isClearingData) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = NolaDialogTokens.destructiveContentColor)
                        Spacer(Modifier.width(8.dp)); Text(stringResource(R.string.settings_clearing_data))
                    } else Text(stringResource(R.string.settings_delete_all))
                }
            },
            dismissButton = { TextButton({ showDeleteDialog = false }, enabled = !isClearingData) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    if (showExportDialog) {
        NolaConfirmDialog(
            stringResource(R.string.settings_export_confirm_title), stringResource(R.string.settings_export_confirm_message),
            stringResource(R.string.settings_export_confirm_action), destructive = false,
            onDismiss = { showExportDialog = false },
            onConfirm = {
                showExportDialog = false
                if (onStartExportArchive != null) onStartExportArchive()
                else {
                    localExportingData = true
                    scope.launch {
                        try { shareExportArchive(onCreateExportArchive()) }
                        catch (c: CancellationException) { throw c }
                        catch (e: Exception) { operationFailed = true; operationMessage = context.getString(R.string.settings_export_failed, e.message ?: "") }
                        finally { localExportingData = false }
                    }
                }
            },
        )
    }

    val settingsScrollOffsets = rememberSaveable(
        saver = mapSaver(save = { it.toMap() }, restore = { it.mapValues { (_, v) -> v as Int }.toMutableMap() })
    ) { mutableMapOf<String, Int>() }

    AnimatedContent(
        targetState = detailSection,
        transitionSpec = { fadeIn(tween(NolaMotion.controlState)) togetherWith fadeOut(tween(NolaMotion.fast)) },
        label = "settings-detail-section",
    ) { activeDetail ->
        SettingsPage(activeDetail, settingsScrollOffsets, onBack = { detailSection = null }, fillViewport = activeDetail == "about") {
            if (state.loadFailed) {
                NolaCard(plain = true) {
                    Text(stringResource(R.string.settings_load_failed), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
                    Text(stringResource(R.string.settings_load_failed_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    NolaActionButton(onRefresh, Modifier.heightIn(min = 44.dp), enabled = !state.isLoading) { Text(stringResource(R.string.common_retry)) }
                }
            }
            operationMessage?.let { SettingsFeedbackCard(it, operationFailed) { operationMessage = null } }

            if (activeDetail == null) {
                NolaRootPageTitle(stringResource(R.string.settings_title))
                NolaGroup(stringResource(R.string.settings_group_preferences)) {
                    IMSettingsRow(NolaConcepts.Settings, R.string.settings_general) { detailSection = "general" }
                }
                NolaGroup(stringResource(R.string.settings_group_connections)) {
                    IMSettingsRow(NolaConcepts.Bots, rememberBotEditorStrings()("title")) { detailSection = "bots" }
                    NolaGroupDivider(inset = 50.dp)
                    IMSettingsRow(NolaConcepts.Experts, R.string.chat_experts, onOpenExperts)
                    NolaGroupDivider(inset = 50.dp)
                    IMSettingsRow(NolaConcepts.Capabilities, R.string.settings_capabilities, onOpenIntelligence)
                }
                NolaGroup(stringResource(R.string.settings_group_security)) {
                    IMSettingsRow(NolaConcepts.Permissions, R.string.settings_permissions_and_data) { detailSection = "privacy" }
                    NolaGroupDivider(inset = 50.dp)
                    IMSettingsRow(NolaConcepts.About, R.string.settings_about) { detailSection = "about" }
                }
                return@SettingsPage
            }

            if (activeDetail == "bots") {
                val botCopy = rememberBotEditorStrings()
                val canAct = state.startingBotKey == null
                var botEditorVisible by rememberSaveable { mutableStateOf(false) }
                var editingBotId by rememberSaveable { mutableStateOf<String?>(null) }
                LaunchedEffect(Unit) { onLoadBots() }
                if (botEditorVisible) {
                    AndroidBotSettingsSheet(
                        botId = editingBotId,
                        onSaved = { onLoadBots() },
                        onDeleted = { onLoadBots() },
                        onDismiss = { botEditorVisible = false },
                    )
                }
                if (state.botsError != null) {
                    SettingsFeedbackCard(state.botsError, true) { onLoadBots() }
                }
                if (state.botsLoading && state.bots.isEmpty()) {
                    NolaCard(plain = true) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            Text(botCopy("loading"), style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                } else if (state.bots.isEmpty()) {
                    NolaCard(plain = true) {
                        Text(botCopy("empty"), style = MaterialTheme.typography.titleSmall)
                        Text(
                            botCopy("emptyMobile"),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    if (state.botsLoading) LinearProgressIndicator(Modifier.fillMaxWidth())
                    NolaGroup {
                        state.bots.forEachIndexed { index, record ->
                            key(record.key) {
                                if (index > 0) NolaGroupDivider(inset = 64.dp)
                                BotRow(
                                    record, botCopy, enabled = canAct,
                                    busy = state.startingBotKey == record.key,
                                    // A Bot that lives on the computer is edited there.
                                    onEdit = if (record.hostId != null) null else {
                                        { editingBotId = record.bot.id; botEditorVisible = true }
                                    },
                                    onStart = { onStartBotConversation(record) },
                                )
                            }
                        }
                    }
                }
                NolaGroup {
                    Row(
                        Modifier.fillMaxWidth().testTag("bots.new")
                            .clickable(canAct, role = Role.Button) { editingBotId = null; botEditorVisible = true }
                            .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
                    ) {
                        Icon(NolaIcons.Plus, null, Modifier.size(18.dp))
                        Text(botCopy("newBot"), style = MaterialTheme.typography.bodyMedium)
                    }
                }
                return@SettingsPage
            }

            if (activeDetail == "about") {
                NolaGroup {
                    val versionName = remember(context) {
                        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty().ifBlank { "—" }
                    }
                    SettingsInfoRow("GitHub", "https://github.com/stuartofmine/Nola")
                    NolaGroupDivider()
                    SettingsInfoRow("Android", "Android ${Build.VERSION.RELEASE}")
                    NolaGroupDivider()
                    SettingsInfoRow(stringResource(R.string.settings_version), versionName)
                    NolaGroupDivider()
                    SettingsInfoRow(stringResource(R.string.settings_about_me), stringResource(R.string.settings_about_created_by))
                    NolaGroupDivider()
                    SoftwareUpdateControls()
                    NolaGroupDivider()
                    var showLogsDialog by rememberSaveable { mutableStateOf(false) }
                    SettingsNavRow(stringResource(R.string.settings_diagnostic_logs), icon = NolaConcepts.Diagnostics) { showLogsDialog = true }
                    NolaGroupDivider()
                    if (showLogsDialog) DiagnosticLogsDialog { showLogsDialog = false }
                    SettingsCopyRow(stringResource(R.string.settings_client_uuid), state.clientUuid.ifBlank { stringResource(R.string.settings_generating) }, state.clientUuid.isNotBlank()) {
                        if (state.clientUuid.isNotBlank()) {
                            context.getSystemService(ClipboardManager::class.java)?.let {
                                it.setPrimaryClip(ClipData.newPlainText(context.getString(R.string.settings_client_uuid), state.clientUuid))
                                Toast.makeText(context, context.getString(R.string.settings_client_uuid_copied), Toast.LENGTH_SHORT).show()
                            }
                        }
                    }
                }
                Column(Modifier.fillMaxWidth().padding(top = 24.dp, bottom = 4.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    val poemColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f)
                    listOf("多年之前的一个黄昏", "我听见巨石落下。有人在耳边轻声说", "“痛苦不会摧毁痛苦的可能性……”").forEach {
                        Text(it, style = MaterialTheme.typography.bodySmall, color = poemColor)
                    }
                }
                return@SettingsPage
            }

            if (activeDetail == "general") {
                NolaGroup {
                    NolaChoiceRow(stringResource(R.string.appearance_title), appearance, listOf(
                        AppearancePreference.System to stringResource(R.string.appearance_system),
                        AppearancePreference.Light to stringResource(R.string.appearance_light),
                        AppearancePreference.Dark to stringResource(R.string.appearance_dark),
                    ), onAppearanceChange)
                    NolaGroupDivider()
                    NolaChoiceRow(stringResource(R.string.settings_font_size), fontScale, listOf(
                        FontScalePreference.Small to stringResource(R.string.settings_font_size_small),
                        FontScalePreference.Standard to stringResource(R.string.settings_font_size_standard),
                        FontScalePreference.Large to stringResource(R.string.settings_font_size_large),
                        FontScalePreference.ExtraLarge to stringResource(R.string.settings_font_size_xlarge),
                    ), onSelectFontScale)
                    NolaGroupDivider()
                    val fonts = listOf(
                        ReadingFontPreference.System to stringResource(R.string.reading_font_system),
                        ReadingFontPreference.Serif to stringResource(R.string.reading_font_serif),
                        ReadingFontPreference.Mono to stringResource(R.string.reading_font_mono),
                    )
                    NolaChoiceRow(stringResource(R.string.reading_font_title), readingFont, fonts, onReadingFontChange)
                    NolaGroupDivider()
                    NolaChoiceRow(stringResource(R.string.ui_font_title), uiFont, fonts, onUiFontChange)
                    NolaGroupDivider()
                    SettingsLanguageRow()
                    NolaGroupDivider()
                    ConversationListOrganizationControls(context)
                }
                SettingsNotificationsCard(onNotifications, { openNotificationSettings(context) }, notificationsAllowed)
                SettingsSubagentRoutingCard()
            }

            if (activeDetail == "privacy") {
                PermissionsAndDataSection(
                    onLoadPolicy = onLoadSecurityPolicy, onPatchPolicy = onPatchSecurityPolicy, onRevokeRule = onRevokeSecurityPolicyRule,
                    cachedPolicy = state.securityPolicy, cachedLoading = state.securityPolicyLoading, cachedError = state.securityPolicyError,
                    onRefreshPolicy = onRefreshSecurityPolicy, onApplyPatch = onApplySecurityPolicyPatch,
                    onApplyPrefixEdit = onApplySecurityPolicyPrefixEdit, onApplyRevokeRule = onApplyRevokeSecurityPolicyRule,
                )
                NolaGroup(stringResource(R.string.settings_data_management)) {
                    SettingsInfoRow(stringResource(R.string.settings_local_data_size), sizeStr)
                    NolaGroupDivider()
                    SettingsNavRow(
                        stringResource(R.string.settings_export_data),
                        description = if (isExportingData) stringResource(R.string.settings_exporting_data) else null,
                        icon = NolaIcons.Share, isBusy = isExportingData, enabled = !isExportingData && !isClearingData,
                    ) { showExportDialog = true }
                    NolaGroupDivider()
                    SettingsActionRow(stringResource(R.string.settings_clear_all_data), NolaIcons.Trash, NolaColors.danger, isClearingData, !isExportingData && !isClearingData) {
                        clearError = false; showDeleteDialog = true
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsLanguageRow() {
    val context = LocalContext.current
    val systemLabel = stringResource(R.string.settings_language_system)
    val options = remember(systemLabel) {
        listOf("" to systemLabel, "zh-Hans" to "简体中文", "zh-Hant" to "繁體中文", "en" to "English",
            "ja" to "日本語", "ko" to "한국어", "de" to "Deutsch", "es" to "Español", "fr" to "Français", "ru" to "Русский")
    }
    val lifecycleOwner = LocalLifecycleOwner.current
    var selectedTag by remember { mutableStateOf(currentAppLanguageTag(context)) }
    DisposableEffect(lifecycleOwner, context) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_RESUME) selectedTag = currentAppLanguageTag(context) }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val selected = options.firstOrNull { (tag, _) ->
            if (tag.isEmpty()) selectedTag.isBlank() else selectedTag.equals(tag, true) || selectedTag.startsWith("$tag-", true)
        }?.first ?: ""
        NolaChoiceRow(stringResource(R.string.settings_language), selected, options, onSelect = { tag ->
            selectedTag = tag
            context.getSystemService(LocaleManager::class.java)?.applicationLocales =
                if (tag.isEmpty()) LocaleList.getEmptyLocaleList() else LocaleList.forLanguageTags(tag)
        })
    } else {
        IMSettingsRow(NolaIcons.Globe, R.string.settings_system_language) {
            runCatching { context.startActivity(Intent(Settings.ACTION_LOCALE_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                .onFailure { Toast.makeText(context, context.getString(R.string.settings_system_language_failed), Toast.LENGTH_SHORT).show() }
        }
    }
}

private fun currentAppLanguageTag(context: Context): String =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        context.getSystemService(LocaleManager::class.java)?.applicationLocales?.toLanguageTags().orEmpty().substringBefore(",")
    } else ""

@Composable
private fun DiagnosticLogsDialog(onDismiss: () -> Unit) {
    val context = LocalContext.current
    var logText by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableStateOf(0) }
    var level by remember { mutableStateOf(DiagnosticLog.effectiveLevel()) }
    var levelMenu by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { while (true) { level = DiagnosticLog.effectiveLevel(); delay(1000) } }
    LaunchedEffect(refresh) {
        failure = null; logText = null
        try { logText = withContext(Dispatchers.IO) { DiagnosticLog.preview() } }
        catch (_: IOException) { failure = context.getString(R.string.common_error) }
        catch (_: SecurityException) { failure = context.getString(R.string.common_error) }
    }
    NolaAlertDialog(
        onDismissRequest = onDismiss, title = { Text(stringResource(R.string.settings_diagnostic_logs)) },
        text = {
            Column {
                Text(stringResource(R.string.settings_log_level))
                Box {
                    TextButton({ levelMenu = true }) { Text(stringResource(level.labelResource())) }
                    DropdownMenu(levelMenu, { levelMenu = false }) {
                        DiagnosticLevel.entries.forEach { choice ->
                            DropdownMenuItem({ Text(stringResource(choice.labelResource())) }, {
                                DiagnosticLog.select(choice); level = DiagnosticLog.effectiveLevel(); levelMenu = false
                                DiagnosticLog.i("Diagnostics", "Log level switched to ${choice.name}")
                                refresh++
                            })
                        }
                    }
                }
                Text(stringResource(R.string.settings_log_level_scope), style = MaterialTheme.typography.bodySmall)
                Row {
                    TextButton({ refresh++ }, enabled = logText != null || failure != null) { Text(stringResource(R.string.settings_log_reload)) }
                    TextButton(enabled = !logText.isNullOrBlank() && !sharing, onClick = {
                        val snapshot = logText ?: return@TextButton
                        sharing = true
                        scope.launch {
                            try { shareDiagnosticPreview(context, snapshot) }
                            catch (c: CancellationException) { throw c }
                            catch (_: Exception) { Toast.makeText(context, R.string.settings_log_share_failed, Toast.LENGTH_LONG).show() }
                            finally { sharing = false }
                        }
                    }) { Text(stringResource(R.string.settings_log_share)) }
                }
                Box(Modifier.fillMaxWidth().heightIn(max = 260.dp)) {
                    val content = logText
                    when {
                        failure != null -> Text(failure.orEmpty(), color = MaterialTheme.colorScheme.error)
                        content == null -> CircularProgressIndicator(Modifier.align(Alignment.Center).size(24.dp))
                        content.isBlank() -> Text(stringResource(R.string.settings_diagnostic_logs_empty))
                        else -> Text(content, style = MaterialTheme.typography.bodySmall, modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()))
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !logText.isNullOrBlank(), onClick = {
                val clipboard = context.getSystemService(ClipboardManager::class.java)
                if (clipboard != null && !logText.isNullOrBlank()) {
                    try {
                        clipboard.setPrimaryClip(ClipData.newPlainText("Nola Logs", logText))
                        Toast.makeText(context, R.string.chat_message_copied, Toast.LENGTH_SHORT).show()
                    } catch (e: SecurityException) {
                        Toast.makeText(context, e.localizedMessage ?: context.getString(R.string.common_error), Toast.LENGTH_LONG).show()
                    }
                }
            }) { Text(stringResource(R.string.chat_message_action_copy)) }
        },
        dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.common_close)) } },
    )
}

private fun DiagnosticLevel.labelResource() = when (this) {
    DiagnosticLevel.ERROR -> R.string.settings_log_level_error
    DiagnosticLevel.WARN -> R.string.settings_log_level_warn
    DiagnosticLevel.INFO -> R.string.settings_log_level_info
    DiagnosticLevel.DEBUG -> R.string.settings_log_level_debug
}

private suspend fun shareDiagnosticPreview(context: Context, snapshot: String) {
    val file = withContext(Dispatchers.IO) {
        val dir = File(context.cacheDir, "diagnostic-exports").apply { mkdirs() }
        val cutoff = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
        dir.listFiles()?.filter { it.extension == "txt" && it.lastModified() < cutoff }?.forEach { it.delete() }
        File.createTempFile("Nola-Diagnostics-", ".txt", dir).also { target ->
            try { target.writeText(snapshot) } catch (e: IOException) { target.delete(); throw e }
        }
    }
    try {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"; putExtra(Intent.EXTRA_STREAM, uri); clipData = ClipData.newRawUri("", uri); addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        context.startActivity(Intent.createChooser(intent, context.getString(R.string.settings_log_share)))
    } catch (e: RuntimeException) { file.delete(); throw e }
}

@Composable
private fun BotRow(
    record: MobileBotRecord, copy: BotEditorStrings, enabled: Boolean, busy: Boolean,
    onEdit: (() -> Unit)?, onStart: () -> Unit,
) {
    val bot = record.bot
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f)
                .then(if (onEdit == null) Modifier else Modifier.testTag("bot.edit." + bot.id).clickable(enabled, copy("settings"), Role.Button, onEdit))
                .heightIn(min = 60.dp).padding(start = NolaSpacing.lg, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            NolaBotAvatarBadge(name = bot.name, avatarColor = bot.avatarColor, avatarImage = bot.avatarImage, size = 36.dp)
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(bot.name, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        listOfNotNull(copy(if (record.hostId == null) "device" else "host"), copy("paused").takeUnless { bot.enabled }).joinToString(" · "),
                        style = MaterialTheme.typography.labelSmall, color = muted, maxLines = 1,
                    )
                }
                val detail = (listOf(bot.description.trim()) + bot.tags.map { "#$it" }).filter { it.isNotEmpty() }.joinToString("  ")
                if (detail.isNotEmpty()) Text(detail, style = MaterialTheme.typography.bodySmall, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        IconButton(
            onStart, enabled = enabled && bot.enabled,
            modifier = Modifier.padding(end = NolaSpacing.xs).testTag((if (record.hostId == null) "bot.start.device." else "bot.start.host.") + bot.id),
        ) {
            if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            else Icon(NolaIcons.Chat, copy("startChat"), Modifier.size(20.dp))
        }
    }
}

@Composable
private fun SettingsPage(
    section: String?, scrollOffsets: MutableMap<String, Int>, onBack: () -> Unit, fillViewport: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background), horizontalAlignment = Alignment.CenterHorizontally) {
        if (section != null) {
            val titleText = if (section == "bots") {
                rememberBotEditorStrings()("title")
            } else {
                val title = when (section) {
                    "general" -> R.string.settings_general
                    "privacy" -> R.string.settings_permissions_and_data
                    "about" -> R.string.settings_about
                    "notifications" -> R.string.notifications_title
                    else -> R.string.settings_title
                }
                stringResource(title)
            }
            NolaSubpageTitle(titleText, onBack)
        }
        NolaPage(scrollKey = section ?: "root", topPadding = 0.dp, savedScrollOffsets = scrollOffsets, fillViewport = fillViewport, content = content)
    }
}

@Composable
private fun ConversationListOrganizationControls(context: Context) {
    val scope = rememberCoroutineScope()
    val directory = rememberConversationDirectoryPreferences(context)
    val confirmed by directory.settings.collectAsStateWithLifecycle()
    var pending by remember(directory) { mutableStateOf<Int?>(null) }
    var readFailed by remember { mutableStateOf(false) }
    var saveFailed by remember { mutableStateOf(false) }
    var retry by remember { mutableIntStateOf(0) }
    val autoArchiveDays = pending ?: confirmed?.days ?: CorePresentationPolicy.autoArchiveDefault
    suspend fun refresh() {
        try {
            directory.refresh()
            readFailed = false
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { readFailed = true }
    }
    LaunchedEffect(directory, retry) { refresh() }
    val off = stringResource(R.string.settings_conversations_auto_archive_off)
    Column(Modifier.fillMaxWidth()) {
        NolaChoiceRow(
            stringResource(R.string.settings_conversations_auto_archive), autoArchiveDays,
            CorePresentationPolicy.archiveChoices(confirmed?.days ?: autoArchiveDays).map { days ->
                days to if (days == 0) off else stringResource(R.string.settings_conversations_auto_archive_days_short, days)
            },
            enabled = confirmed != null && !readFailed && pending == null,
            optionTag = { "settings.conversations.autoArchive.$it" },
            onSelect = { days ->
                val original = confirmed
                if (original != null && original.days != days && pending == null) {
                    pending = days
                    saveFailed = false
                    scope.launch(start = CoroutineStart.UNDISPATCHED) {
                        try { directory.save(days, original) }
                        catch (e: CancellationException) { throw e }
                        catch (_: Exception) {
                            saveFailed = true
                            refresh()
                        } finally { pending = null }
                    }
                }
            },
        )
        if (readFailed || saveFailed) {
            Text(
                stringResource(if (readFailed) R.string.settings_preference_read_failed else R.string.settings_preference_save_failed),
                modifier = Modifier.padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.md),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
            )
            if (readFailed) TextButton(onClick = { retry++ }) { Text(stringResource(R.string.common_retry)) }
        }
    }
}

@Composable
private fun IMSettingsRow(icon: Int, label: Int, onClick: () -> Unit) =
    IMSettingsRowContainer(label, onClick) { Icon(painterResource(icon), null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface) }

@Composable
private fun IMSettingsRow(icon: ImageVector, label: Int, onClick: () -> Unit) =
    IMSettingsRowContainer(stringResource(label), onClick) { Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface) }

@Composable
private fun IMSettingsRow(icon: ImageVector, label: String, onClick: () -> Unit) =
    IMSettingsRowContainer(label, onClick) { Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface) }

@Composable
private fun IMSettingsRowContainer(label: Int, onClick: () -> Unit, iconContent: @Composable () -> Unit) =
    IMSettingsRowContainer(stringResource(label), onClick, iconContent)

@Composable
private fun IMSettingsRowContainer(label: String, onClick: () -> Unit, iconContent: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) { iconContent() }
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        Icon(painterResource(R.drawable.nola_chevron), null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.78f))
    }
}

@Composable
private fun SettingsSubagentRoutingCard(modelsViewModel: ModelsViewModel = hiltViewModel()) {
    val modelsState by modelsViewModel.uiState.collectAsStateWithLifecycle()
    var expanded by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(modelsViewModel) { modelsViewModel.onRoutingVisible() }
    OnCoreChange("settings") { modelsViewModel.reloadSubagentRouting() }
    // The model picker can be opened before ever visiting Connections. Only
    // device-side routing uses this phone's signed-in account.
    LaunchedEffect(modelsViewModel, expanded, modelsState.hasLoaded, modelsState.subagentRoutingUsesHost) {
        if (expanded && modelsState.hasLoaded && !modelsState.subagentRoutingUsesHost) modelsViewModel.loadChatGptPlanStatus()
    }
    val options = remember(
        modelsState.subagentRoutingUsesHost, modelsState.activeHostOnline, modelsState.hostModelProfiles, modelsState.configuredApiModels,
        modelsState.chatGptPlan, modelsState.installedLocalModels,
    ) { buildSubagentRoutingModelOptions(modelsState) }
    val owner = if (modelsState.subagentRoutingUsesHost) {
        modelsState.savedWebHosts.firstOrNull { it.id == modelsState.activeWebHostId }?.displayName?.takeIf { it.isNotBlank() }
            ?: stringResource(R.string.models_web_host)
    } else stringResource(R.string.permission_location_device)
    SubagentRoutingSection(
        config = modelsState.subagentRouting,
        owner = owner,
        hostOffline = modelsState.subagentRoutingUsesHost && !modelsState.activeHostOnline && modelsState.subagentRoutingError != null,
        loaded = modelsState.subagentRoutingLoaded,
        options = options,
        saving = modelsState.subagentRoutingSaving,
        error = modelsState.subagentRoutingError,
        expanded = expanded,
        onToggleExpanded = { expanded = !expanded },
        onSelectDefaultSubagent = modelsViewModel::setDefaultSubagentModel,
        onSelectFastModel = modelsViewModel::setFastModel,
        onSelectStrongModel = modelsViewModel::setStrongModel,
        onRetry = modelsViewModel::reloadSubagentRouting,
    )
}

internal const val SETTINGS_NOTIFICATION_CENTER_TEST_TAG = "settings_notification_center"
internal const val SETTINGS_NOTIFICATION_PERMISSION_TEST_TAG = "settings_notification_permission"

@Composable
internal fun SettingsNotificationsCard(onNotifications: () -> Unit, onNotificationSettings: () -> Unit, notificationsAllowed: Boolean) {
    NolaGroup {
        SettingsNavRow(stringResource(R.string.notifications_title), icon = NolaConcepts.Notifications, modifier = Modifier.testTag(SETTINGS_NOTIFICATION_CENTER_TEST_TAG), onClick = onNotifications)
        NolaGroupDivider(inset = 50.dp)
        SettingsNavRow(
            stringResource(R.string.settings_notification_permissions),
            description = stringResource(if (notificationsAllowed) R.string.settings_notification_permissions_allowed else R.string.settings_notification_permissions_blocked),
            icon = NolaConcepts.Permissions,
            modifier = Modifier.testTag(SETTINGS_NOTIFICATION_PERMISSION_TEST_TAG), onClick = onNotificationSettings,
        )
    }
}

internal fun openNotificationSettings(context: Context) {
    val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply { putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName) }
    runCatching { context.startActivity(intent) }.onFailure {
        runCatching { context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}"))) }.onFailure { e ->
            Toast.makeText(context, e.localizedMessage ?: context.getString(R.string.common_error), Toast.LENGTH_LONG).show()
        }
    }
}

@Composable
private fun SettingsFeedbackCard(message: String, isError: Boolean, onDismiss: () -> Unit) {
    val tint = if (isError) MaterialTheme.colorScheme.error else NolaColors.success
    NolaCard(plain = true) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (isError) NolaIcons.Error else NolaIcons.CheckCircle, null, Modifier.size(20.dp), tint = tint)
            Spacer(Modifier.width(NolaSpacing.sm))
            Text(message, style = MaterialTheme.typography.bodyMedium, color = if (isError) tint else MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
            IconButton(onDismiss) { Icon(NolaIcons.Close, stringResource(R.string.common_dismiss), Modifier.size(18.dp)) }
        }
    }
}

@Composable
fun SettingsNavRow(
    label: String, description: String? = null, icon: ImageVector,
    isBusy: Boolean = false, enabled: Boolean = true, modifier: Modifier = Modifier, onClick: () -> Unit,
) {
    Row(
        modifier.fillMaxWidth().clickable(enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) { Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurface) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
            Text(label, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!description.isNullOrBlank()) Text(description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        if (isBusy) CircularProgressIndicator(Modifier.size(24.dp).padding(3.dp), strokeWidth = 2.dp)
        else Icon(painterResource(R.drawable.nola_chevron), null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
fun SettingsInfoRow(label: String, value: String) {
    AdaptiveSettingsValueRow(label, Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm), 3.dp) { wide ->
        Text(value, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = if (wide) TextAlign.End else TextAlign.Start, modifier = if (wide) Modifier.weight(1f) else Modifier)
    }
}

@Composable
fun SettingsCopyRow(label: String, value: String, enabled: Boolean = true, onClick: () -> Unit) {
    val valueColor = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    AdaptiveSettingsValueRow(label, Modifier.fillMaxWidth().clickable(enabled, role = Role.Button, onClick = onClick).heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm), 4.dp) { wide ->
        Row(if (wide) Modifier.weight(1f) else Modifier, horizontalArrangement = if (wide) Arrangement.End else Arrangement.Start, verticalAlignment = Alignment.CenterVertically) {
            Text(value, style = MaterialTheme.typography.bodySmall, color = valueColor, maxLines = if (wide) 1 else 2, overflow = TextOverflow.Ellipsis,
                textAlign = if (wide) TextAlign.End else TextAlign.Start, modifier = if (wide) Modifier.weight(1f, false) else Modifier.weight(1f))
            if (enabled) { Spacer(Modifier.width(6.dp)); Icon(NolaIcons.Copy, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary) }
        }
    }
}

@Composable
private fun AdaptiveSettingsValueRow(label: String, modifier: Modifier, stackedSpacing: Dp, valueContent: @Composable RowScope.(Boolean) -> Unit) {
    BoxWithConstraints(modifier) {
        if (maxWidth >= 360.dp) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f)); valueContent(true)
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(stackedSpacing)) {
                Text(label, style = MaterialTheme.typography.bodyMedium); Row(verticalAlignment = Alignment.CenterVertically) { valueContent(false) }
            }
        }
    }
}

@Composable
fun SettingsActionRow(
    label: String, icon: ImageVector, tint: Color = MaterialTheme.colorScheme.error, isBusy: Boolean = false, enabled: Boolean = true, onClick: () -> Unit,
) {
    Row(Modifier.fillMaxWidth().clickable(enabled, role = Role.Button, onClick = onClick).heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            if (isBusy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = tint) else Icon(icon, null, Modifier.size(18.dp), tint = tint)
        }
        Spacer(Modifier.width(NolaSpacing.md))
        Text(label, style = MaterialTheme.typography.bodyMedium, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
    }
}
