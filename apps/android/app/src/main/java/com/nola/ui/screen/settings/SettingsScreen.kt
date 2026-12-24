package com.nola.ui.screen.settings

import android.app.LocaleManager
import android.content.*
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.LocaleList
import android.provider.Settings
import android.text.format.Formatter
import android.util.Base64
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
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
import com.nola.data.local.datastore.*
import com.nola.ui.components.*
import com.nola.ui.screen.chat.AndroidConversationOrganizationPrefs
import com.nola.ui.screen.models.ModelsViewModel
import com.nola.ui.screen.models.SubagentRoutingSection
import com.nola.ui.screen.models.buildSubagentRoutingModelOptions
import com.nola.ui.screen.notifications.NotificationCenterScreen
import com.nola.ui.theme.NolaContinuousShape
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
    onOpenModels: () -> Unit = {},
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
                    onOpenModels = onOpenModels, onOpenIntelligence = onOpenIntelligence,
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
    onOpenModels: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onOpenConversation: ((String) -> Unit)? = null,
    viewModel: SettingsViewModel = hiltViewModel(),
    detailState: MutableState<String?> = rememberSaveable { mutableStateOf<String?>(null) },
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val appearance by viewModel.appearance.collectAsStateWithLifecycle(AppearancePreference.System)
    val readingFont by viewModel.readingFont.collectAsStateWithLifecycle(ReadingFontPreference.System)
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
        onOpenDataSources = onOpenDataSources, onOpenModels = onOpenModels,
        onOpenIntelligence = onOpenIntelligence, onOpenExperts = onOpenExperts,
        onLoadBots = viewModel::loadBots,
        onCreateBot = { name, desc, color, img, tags, done -> viewModel.createBot(name, desc, color, img, tags, done) },
        onStartBotConversation = { botId -> viewModel.startBotConversation(botId) { convId -> onOpenConversation?.invoke(convId) } },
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
    onOpenModels: () -> Unit = {},
    onOpenIntelligence: () -> Unit = {},
    onOpenExperts: () -> Unit = {},
    onLoadBots: () -> Unit = {},
    onCreateBot: (String, String, String, String?, List<String>, () -> Unit) -> Unit = { _, _, _, _, _, _ -> },
    onStartBotConversation: (String) -> Unit = {},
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
                MobileSettingsGroup(R.string.settings_group_preferences) {
                    IMSettingsRow(R.drawable.nola_settings, R.string.settings_general) { detailSection = "general" }
                }
                MobileSettingsGroup(R.string.settings_group_connections) {
                    IMSettingsRow(R.drawable.nola_models, R.string.models_title, onOpenModels)
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 34.dp))
                    IMSettingsRow(Icons.Outlined.SmartToy, "Bots") { detailSection = "bots" }
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 34.dp))
                    IMSettingsRow(R.drawable.nola_person, R.string.chat_experts, onOpenExperts)
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 34.dp))
                    IMSettingsRow(Icons.Outlined.Extension, R.string.settings_capabilities, onOpenIntelligence)
                }
                MobileSettingsGroup(R.string.settings_group_security) {
                    IMSettingsRow(Icons.Outlined.Shield, R.string.settings_permissions_and_data) { detailSection = "privacy" }
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp, modifier = Modifier.padding(start = 34.dp))
                    IMSettingsRow(Icons.Outlined.Info, R.string.settings_about) { detailSection = "about" }
                }
                return@SettingsPage
            }

            if (activeDetail == "bots") {
                val isZh = java.util.Locale.getDefault().language.startsWith("zh")
                val modelsViewModel: ModelsViewModel = hiltViewModel()
                val modelsState by modelsViewModel.uiState.collectAsStateWithLifecycle()
                val modelChoices = remember(
                    modelsState.activeHostOnline, modelsState.hostModelProfiles, modelsState.configuredApiModels,
                    modelsState.officialModels, modelsState.chatGptPlan, modelsState.installedLocalModels,
                ) { buildSubagentRoutingModelOptions(modelsState).map { it.value to it.label } }
                var botEditorVisible by rememberSaveable { mutableStateOf(false) }
                var editingBotId by rememberSaveable { mutableStateOf<String?>(null) }
                var pendingDeleteBot by remember { mutableStateOf<MobileBotRecord?>(null) }
                val deleteScope = rememberCoroutineScope()
                val deleteContext = LocalContext.current
                LaunchedEffect(Unit) { onLoadBots() }
                pendingDeleteBot?.let { target ->
                    NolaAlertDialog(
                        onDismissRequest = { pendingDeleteBot = null },
                        title = { Text(if (isZh) "删除 Bot" else "Delete Bot") },
                        text = { Text(if (isZh) "确定删除「${target.name}」吗？该 Bot 的配置和独立工作区文档将被移除。" else "Delete \"${target.name}\"? Its configuration and workspace docs will be removed.") },
                        confirmButton = {
                            NolaActionButton(
                                onClick = {
                                    pendingDeleteBot = null
                                    deleteScope.launch {
                                        withContext(Dispatchers.IO) {
                                            runCatching {
                                                val rt = dagger.hilt.android.EntryPointAccessors.fromApplication(
                                                    deleteContext.applicationContext,
                                                    com.nola.ui.screen.chat.HistoricalPartRuntimeEntryPoint::class.java,
                                                ).applicationRuntime()
                                                rt.execute(kotlinx.serialization.json.buildJsonObject {
                                                    put("type", kotlinx.serialization.json.JsonPrimitive("bot_delete"))
                                                    put("id", kotlinx.serialization.json.JsonPrimitive(target.id))
                                                })
                                            }
                                        }
                                        onLoadBots()
                                    }
                                },
                                destructive = true,
                            ) { Text(if (isZh) "删除" else "Delete") }
                        },
                        dismissButton = {
                            TextButton(onClick = { pendingDeleteBot = null }) {
                                Text(if (isZh) "取消" else "Cancel")
                            }
                        },
                    )
                }
                if (botEditorVisible) {
                    AndroidBotSettingsSheet(
                        botId = editingBotId,
                        availableModelChoices = modelChoices,
                        onSaved = { onLoadBots() },
                        onDeleted = { onLoadBots() },
                        onDismiss = { botEditorVisible = false },
                    )
                }
                if (state.botsError != null) {
                    SettingsFeedbackCard(state.botsError, true) { onLoadBots() }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    NolaActionButton(
                        onClick = {
                            editingBotId = null
                            botEditorVisible = true
                        },
                        modifier = Modifier.heightIn(min = 40.dp),
                    ) {
                        Text(if (isZh) "新建 Bot" else "New Bot")
                    }
                }
                if (state.botsLoading && state.bots.isEmpty()) {
                    NolaCard(plain = true) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            Text(if (isZh) "正在加载 Bot…" else "Loading Bots…", style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                } else if (state.bots.isEmpty()) {
                    NolaCard(plain = true) {
                        Text(if (isZh) "暂无长期 Bot" else "No Bots Yet", style = MaterialTheme.typography.titleSmall)
                        Text(
                            if (isZh) "点击上方「新建 Bot」直接在本机创建，无需连接宿主机；若已配对宿主机，授权的 Bot 也会自动显示。"
                            else "Tap New Bot above to create one on-device without a Host, or pair a Host to see mobile-enabled Bots.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    state.bots.forEach { bot ->
                        NolaCard(plain = true) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                NolaBotAvatarBadge(name = bot.name, avatarColor = bot.avatarColor, avatarImage = bot.avatarImage, size = 40.dp)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(bot.name, style = MaterialTheme.typography.titleSmall)
                                    if (bot.description.isNotBlank()) {
                                        Text(bot.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
                                    }
                                    if (bot.tags.isNotEmpty()) {
                                        Text(bot.tags.joinToString("  ") { "#$it" }, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
                                    }
                                }
                                if (!bot.isFromHost) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                                        IconButton(onClick = {
                                            editingBotId = bot.id
                                            botEditorVisible = true
                                        }) {
                                            Icon(Icons.Filled.Tune, contentDescription = if (isZh) "Bot 设置" else "Bot Settings", tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                        }
                                        IconButton(onClick = { pendingDeleteBot = bot }) {
                                            Icon(Icons.Filled.Delete, contentDescription = if (isZh) "删除 Bot" else "Delete Bot", tint = NolaColors.danger)
                                        }
                                    }
                                }
                            }
                            NolaActionButton(
                                onClick = { onStartBotConversation(bot.id) },
                                enabled = state.startingBotId == null,
                                modifier = Modifier.fillMaxWidth().heightIn(min = 42.dp),
                            ) {
                                if (state.startingBotId == bot.id) {
                                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                                } else {
                                    Text(if (isZh) "开始对话" else "Start Chat")
                                }
                            }
                        }
                    }
                }
                return@SettingsPage
            }

            if (activeDetail == "about") {
                NolaCard(plain = true) {
                    val versionName = remember(context) {
                        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty().ifBlank { "—" }
                    }
                    SettingsInfoRow("GitHub", "https://github.com/stuartofmine/Nola")
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)
                    SettingsInfoRow("Android", "Android ${Build.VERSION.RELEASE}")
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)
                    SettingsInfoRow(stringResource(R.string.settings_version), versionName)
                    HorizontalDivider(color = NolaColors.hairlineBorder, thickness = 0.5.dp)
                    SettingsInfoRow(stringResource(R.string.settings_about_me), stringResource(R.string.settings_about_created_by))
                    SoftwareUpdateControls()
                    var showLogsDialog by rememberSaveable { mutableStateOf(false) }
                    SettingsNavRow(stringResource(R.string.settings_diagnostic_logs), icon = Icons.Filled.Description) { showLogsDialog = true }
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
                NolaCard(plain = true) {
                    NolaSectionTitle(title = stringResource(R.string.appearance_title))
                    SegmentedPreferenceChoices(
                        selected = appearance,
                        choices = listOf(AppearancePreference.System to stringResource(R.string.appearance_system),
                            AppearancePreference.Light to stringResource(R.string.appearance_light), AppearancePreference.Dark to stringResource(R.string.appearance_dark)),
                        onSelect = onAppearanceChange, minHeight = 48.dp, fallbackColumns = 1,
                    )
                    Box(Modifier.padding(top = 8.dp)) { NolaSectionTitle(title = stringResource(R.string.reading_font_title)) }
                    ReadingFontChoices(readingFont, onReadingFontChange)
                    Box(Modifier.padding(top = 8.dp)) { NolaSectionTitle(title = stringResource(R.string.settings_font_size)) }
                    SegmentedPreferenceChoices(
                        selected = fontScale,
                        choices = listOf(FontScalePreference.Small to stringResource(R.string.settings_font_size_small),
                            FontScalePreference.Standard to stringResource(R.string.settings_font_size_standard),
                            FontScalePreference.Large to stringResource(R.string.settings_font_size_large),
                            FontScalePreference.ExtraLarge to stringResource(R.string.settings_font_size_xlarge)),
                        onSelect = onSelectFontScale, minHeight = 44.dp, horizontalPadding = 6.dp, fallbackColumns = 2,
                    )
                    Box(Modifier.padding(top = 8.dp)) { NolaSectionTitle(title = stringResource(R.string.ui_font_title)) }
                    ReadingFontChoices(uiFont, onUiFontChange)
                    Box(Modifier.padding(top = 8.dp)) { ConversationListOrganizationControls(context) }
                }
                SettingsLanguageCard()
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
                NolaCard(plain = true) {
                    NolaSectionTitle(title = stringResource(R.string.settings_data_management))
                    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(vertical = NolaSpacing.sm), verticalAlignment = Alignment.CenterVertically) {
                        NolaIconBadge(Icons.Filled.Storage, size = 28.dp); Spacer(Modifier.width(NolaSpacing.sm))
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.settings_local_data_size), style = MaterialTheme.typography.bodyMedium)
                            Text(sizeStr, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
                    SettingsNavRow(
                        stringResource(R.string.settings_export_data),
                        description = if (isExportingData) stringResource(R.string.settings_exporting_data) else null,
                        icon = Icons.Filled.FileUpload, isBusy = isExportingData, enabled = !isExportingData && !isClearingData,
                    ) { showExportDialog = true }
                }
                NolaCard(plain = true) {
                    NolaSectionTitle(title = stringResource(R.string.settings_reset))
                    Text(stringResource(R.string.settings_reset_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = NolaSpacing.xs))
                    SettingsActionRow(stringResource(R.string.settings_clear_all_data), Icons.Filled.Delete, NolaColors.danger, isClearingData, !isExportingData && !isClearingData) {
                        clearError = false; showDeleteDialog = true
                    }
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
    NolaCard(plain = true) {
        NolaSectionTitle(Icons.Filled.Language, stringResource(R.string.settings_language))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                options.forEach { (tag, label) ->
                    val isSelected = if (tag.isEmpty()) selectedTag.isBlank()
                        else selectedTag.equals(tag, true) || selectedTag.startsWith("$tag-", true)
                    NolaChoiceFilterChip(isSelected, onClick = {
                        selectedTag = tag
                        context.getSystemService(LocaleManager::class.java)?.applicationLocales =
                            if (tag.isEmpty()) LocaleList.getEmptyLocaleList() else LocaleList.forLanguageTags(tag)
                    }, label = { Text(label, maxLines = 1) })
                }
            }
        } else {
            SettingsNavRow(stringResource(R.string.settings_system_language), icon = Icons.Filled.Language) {
                runCatching { context.startActivity(Intent(Settings.ACTION_LOCALE_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                    .onFailure { Toast.makeText(context, context.getString(R.string.settings_system_language_failed), Toast.LENGTH_SHORT).show() }
            }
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
private fun ReadingFontChoices(selected: ReadingFontPreference, onSelect: (ReadingFontPreference) -> Unit) =
    SegmentedPreferenceChoices(
        selected = selected,
        choices = listOf(ReadingFontPreference.System to stringResource(R.string.reading_font_system),
            ReadingFontPreference.Serif to stringResource(R.string.reading_font_serif), ReadingFontPreference.Mono to stringResource(R.string.reading_font_mono)),
        onSelect = onSelect, minHeight = 44.dp, fallbackColumns = 0,
    )

@Composable
private fun <T> SegmentedPreferenceChoices(
    selected: T,
    choices: List<Pair<T, String>>,
    onSelect: (T) -> Unit,
    minHeight: Dp = 44.dp,
    horizontalPadding: Dp = 8.dp,
    fallbackColumns: Int = 1,
) {
    val style = MaterialTheme.typography.labelLarge
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val haptics = rememberNolaHaptics()
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val spacing = 2.dp
        val fitsSingleRow = fallbackColumns == 0 || choices.all { (_, label) ->
            val segW = (maxWidth - 6.dp - spacing * (choices.size - 1)) / choices.size
            with(density) { measurer.measure(label, style = style, softWrap = false).size.width.toDp() } + horizontalPadding * 2 <= segW
        }
        val trackShape = if (fitsSingleRow || fallbackColumns == 1) CircleShape else RoundedCornerShape(20.dp)
        val option: @Composable (T, String, Modifier) -> Unit = { choice, label, mod ->
            val isSelected = selected == choice
            Box(
                mod.heightIn(min = minHeight).clip(CircleShape)
                    .background(if (isSelected) NolaColors.segmentSelected else Color.Transparent)
                    .selectable(isSelected, role = Role.RadioButton) { if (!isSelected) haptics.selection(); onSelect(choice) }
                    .padding(horizontal = horizontalPadding, vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(label, style = style, color = if (isSelected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
            }
        }
        Box(Modifier.fillMaxWidth().background(NolaColors.segmentTrack, trackShape).border(1.dp, NolaColors.glassBorder, trackShape).padding(3.dp).selectableGroup()) {
            if (fitsSingleRow) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(spacing)) {
                    choices.forEach { (c, l) -> option(c, l, Modifier.weight(1f)) }
                }
            } else if (fallbackColumns == 2) {
                Column(verticalArrangement = Arrangement.spacedBy(spacing)) {
                    choices.chunked(2).forEach { row ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(spacing)) {
                            row.forEach { (c, l) -> option(c, l, Modifier.weight(1f)) }
                        }
                    }
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(spacing)) {
                    choices.forEach { (c, l) -> option(c, l, Modifier.fillMaxWidth()) }
                }
            }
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
                "Bots"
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
            Row(Modifier.widthIn(max = 840.dp).fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = nolaPageGutter()), verticalAlignment = Alignment.CenterVertically) {
                NolaIconButton(stringResource(R.string.common_back), onBack) { Icon(painterResource(R.drawable.nola_back), stringResource(R.string.common_back)) }
                Text(titleText, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f).padding(start = NolaSpacing.xs))
            }
        }
        NolaPage(scrollKey = section ?: "root", topPadding = 0.dp, savedScrollOffsets = scrollOffsets, fillViewport = fillViewport, content = content)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConversationListOrganizationControls(context: Context) {
    val scope = rememberCoroutineScope()
    var autoArchiveDays by remember { mutableStateOf(AndroidConversationOrganizationPrefs.autoArchiveDays(context)) }
    LaunchedEffect(context) {
        val (_, coreDays) = AndroidConversationOrganizationPrefs.syncFromCore(context)
        autoArchiveDays = coreDays
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
        NolaSectionTitle(title = stringResource(R.string.settings_conversations_auto_archive))
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            listOf(0, 3, 7, 14, 30, 90).forEach { days ->
                NolaChoiceFilterChip(
                    selected = autoArchiveDays == days,
                    onClick = {
                        autoArchiveDays = days
                        AndroidConversationOrganizationPrefs.setAutoArchiveDays(context, days)
                        scope.launch { AndroidConversationOrganizationPrefs.persistAutoArchiveDaysToCore(context, days) }
                    },
                    label = {
                        Text(if (days == 0) stringResource(R.string.settings_conversations_auto_archive_off) else stringResource(R.string.settings_conversations_auto_archive_days_short, days))
                    },
                )
            }
        }
    }
}

@Composable
private fun MobileSettingsGroup(label: Int, content: @Composable () -> Unit) {
    val cardShape = NolaContinuousShape(18.dp)
    Column(Modifier.fillMaxWidth()) {
        Text(stringResource(label), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 4.dp, bottom = 6.dp))
        Column(Modifier.fillMaxWidth().clip(cardShape).background(NolaColors.glassBrush, cardShape).border(0.75.dp, NolaColors.hairlineBorder, cardShape).padding(horizontal = 14.dp)) {
            content()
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
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 50.dp).padding(vertical = 8.dp),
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
    val options = remember(
        modelsState.activeHostOnline, modelsState.hostModelProfiles, modelsState.configuredApiModels,
        modelsState.officialModels, modelsState.chatGptPlan, modelsState.installedLocalModels,
    ) { buildSubagentRoutingModelOptions(modelsState) }
    SubagentRoutingSection(
        config = modelsState.subagentRouting,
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

@Composable
private fun MobileBotAvatarBadge(bot: MobileBotRecord) {
    val bitmap = remember(bot.avatarImage) {
        val raw = bot.avatarImage?.trim().orEmpty()
        if (!raw.startsWith("data:image/")) return@remember null
        val comma = raw.indexOf(',')
        if (comma < 0) return@remember null
        runCatching {
            val bytes = Base64.decode(raw.substring(comma + 1), Base64.DEFAULT)
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
        }.getOrNull()
    }
    val accent = remember(bot.avatarColor) {
        when (bot.avatarColor?.lowercase()) {
            "blue" -> Color(0xFF2563EB)
            "purple", "indigo" -> Color(0xFF4F46E5)
            "green", "emerald" -> Color(0xFF059669)
            "orange", "amber" -> Color(0xFFD97706)
            "red", "pink", "rose" -> Color(0xFFE11D48)
            else -> Color(0xFF0D9488)
        }
    }
    Box(
        modifier = Modifier.size(40.dp).clip(CircleShape).background(accent),
        contentAlignment = Alignment.Center,
    ) {
        if (bitmap != null) {
            Image(
                bitmap = bitmap,
                contentDescription = bot.name,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Text(
                text = bot.name.trim().take(1).uppercase().ifEmpty { "B" },
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                color = Color.White,
            )
        }
    }
}

internal const val SETTINGS_NOTIFICATION_CENTER_TEST_TAG = "settings_notification_center"
internal const val SETTINGS_NOTIFICATION_PERMISSION_TEST_TAG = "settings_notification_permission"

@Composable
internal fun SettingsNotificationsCard(onNotifications: () -> Unit, onNotificationSettings: () -> Unit, notificationsAllowed: Boolean) {
    NolaCard(plain = true) {
        NolaSectionTitle(title = stringResource(R.string.notifications_title))
        SettingsNavRow(stringResource(R.string.notifications_title), icon = Icons.Filled.Notifications, modifier = Modifier.testTag(SETTINGS_NOTIFICATION_CENTER_TEST_TAG), onClick = onNotifications)
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.12f))
        SettingsNavRow(
            stringResource(R.string.settings_notification_permissions),
            description = stringResource(if (notificationsAllowed) R.string.settings_notification_permissions_allowed else R.string.settings_notification_permissions_blocked),
            icon = if (notificationsAllowed) Icons.Filled.Notifications else Icons.Filled.NotificationsOff,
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
            Icon(if (isError) Icons.Filled.ErrorOutline else Icons.Filled.CheckCircle, null, Modifier.size(20.dp), tint = tint)
            Spacer(Modifier.width(NolaSpacing.sm))
            Text(message, style = MaterialTheme.typography.bodyMedium, color = if (isError) tint else MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
            IconButton(onDismiss) { Icon(Icons.Filled.Close, stringResource(R.string.common_dismiss), Modifier.size(18.dp)) }
        }
    }
}

@Composable
fun SettingsNavRow(
    label: String, description: String? = null, icon: ImageVector,
    isBusy: Boolean = false, enabled: Boolean = true, modifier: Modifier = Modifier, onClick: () -> Unit,
) {
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 56.dp).padding(horizontal = NolaSpacing.sm, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        NolaIconBadge(icon, size = 32.dp); Spacer(Modifier.width(NolaSpacing.sm))
        Column(Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (!description.isNullOrBlank()) Text(description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        if (isBusy) CircularProgressIndicator(Modifier.size(24.dp).padding(3.dp), strokeWidth = 2.dp)
        else Icon(painterResource(R.drawable.nola_chevron), null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
fun SettingsInfoRow(label: String, value: String) {
    AdaptiveSettingsValueRow(label, Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(vertical = NolaSpacing.sm), 3.dp) { wide ->
        Text(value, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = if (wide) TextAlign.End else TextAlign.Start, modifier = if (wide) Modifier.weight(1f) else Modifier)
    }
}

@Composable
fun SettingsCopyRow(label: String, value: String, enabled: Boolean = true, onClick: () -> Unit) {
    val valueColor = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    AdaptiveSettingsValueRow(label, Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled, role = Role.Button, onClick = onClick).heightIn(min = 56.dp).padding(vertical = NolaSpacing.sm), 4.dp) { wide ->
        Row(if (wide) Modifier.weight(1f) else Modifier, horizontalArrangement = if (wide) Arrangement.End else Arrangement.Start, verticalAlignment = Alignment.CenterVertically) {
            Text(value, style = MaterialTheme.typography.bodySmall, color = valueColor, maxLines = if (wide) 1 else 2, overflow = TextOverflow.Ellipsis,
                textAlign = if (wide) TextAlign.End else TextAlign.Start, modifier = if (wide) Modifier.weight(1f, false) else Modifier.weight(1f))
            if (enabled) { Spacer(Modifier.width(6.dp)); Icon(Icons.Filled.ContentCopy, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary) }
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
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(enabled, role = Role.Button, onClick = onClick).heightIn(min = 56.dp).padding(vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            if (isBusy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = tint) else Icon(icon, null, Modifier.size(18.dp), tint = tint)
        }
        Spacer(Modifier.width(NolaSpacing.sm))
        Text(label, style = MaterialTheme.typography.bodyMedium, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
    }
}
