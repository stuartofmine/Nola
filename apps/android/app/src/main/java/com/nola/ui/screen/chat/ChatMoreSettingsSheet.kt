package com.nola.ui.screen.chat

import androidx.activity.compose.BackHandler
import com.nola.data.local.CorePresentationPolicy
import androidx.compose.animation.*
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.nola.R
import com.nola.core.AndroidAgentPermissionMode
import com.nola.domain.model.*
import com.nola.domain.model.contextSize
import com.nola.domain.model.tokenCount
import com.nola.ui.components.*
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import kotlinx.coroutines.*


/** What holds for one chat. Settings for all chats are in the settings of the app. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatMoreSettingsScreen(
    selectedModel: ModelInfo?,
    contextUsage: ContextUsage?,
    hostComputerUseStatus: HostComputerUseStatus? = null,
    hostNativeBrowserStatus: HostNativeBrowserStatus? = null,
    permissionMode: AndroidAgentPermissionMode,
    hybridDeviceToolsEnabled: Boolean,
    hybridDeviceCapabilities: Set<String>,
    pairedHostIdentity: String,
    responseStyleOverride: String?,
    draftParameters: ModelParameters,
    reasoningEfforts: List<String> = emptyList(),
    conversationId: String?,
    generationOverride: ConversationGenerationOverride,
    onPermissionModeChange: suspend (AndroidAgentPermissionMode) -> Unit,
    onHybridDeviceToolsChange: (Boolean) -> Unit,
    onHybridDeviceCapabilityChange: (String, Boolean) -> Unit,
    onForgetHostPairing: suspend (String) -> Unit,
    onResponseStyleChange: suspend (String?) -> Unit,
    loadAnswering: suspend () -> Answering,
    onSaveParameters: suspend (ModelParameters) -> Unit,
    onSaveGenerationOverride: suspend (ConversationGenerationOverride) -> Unit,
    onReloadParameters: () -> Boolean,
    onOpenContextSettings: () -> Unit,
    onDismissGuardStateChange: (saving: Boolean, dirty: Boolean) -> Unit = { _, _ -> },
    dismissAttemptTick: Int = 0,
    onBack: () -> Unit,
) {
    val modelKey = selectedModel?.selectionId
    var showModelParameters by rememberSaveable(modelKey) { mutableStateOf(false) }
    var showConversationLimits by rememberSaveable(conversationId, modelKey) { mutableStateOf(false) }
    var conversationLimitsSaving by remember(conversationId, modelKey) { mutableStateOf(false) }
    var conversationLimitsError by rememberSaveable(conversationId, modelKey) { mutableStateOf<String?>(null) }
    var outputLimitText by rememberSaveable(conversationId, modelKey, generationOverride.maxOutputTokens) {
        mutableStateOf(generationOverride.maxOutputTokens?.toString().orEmpty())
    }
    var parameterSaving by remember(modelKey) { mutableStateOf(false) }
    var parameterDirty by rememberSaveable(modelKey) { mutableStateOf(false) }
    var parameterError by rememberSaveable(modelKey) { mutableStateOf<String?>(null) }
    var parameterDraftVersion by rememberSaveable(modelKey) { mutableStateOf(0L) }
    LaunchedEffect(showModelParameters) { if (!showModelParameters) parameterDirty = false }
    val currentModelId by rememberUpdatedState(modelKey)
    var localResponseStyle by rememberSaveable(responseStyleOverride) { mutableStateOf(responseStyleOverride) }
    var responseStyleSaving by remember { mutableStateOf(false) }
    var localPermissionMode by rememberSaveable(permissionMode) { mutableStateOf(permissionMode) }
    var permissionSaving by remember { mutableStateOf(false) }

    var pendingDiscardAction by remember { mutableStateOf<(() -> Unit)?>(null) }
    var statusMessage by rememberSaveable { mutableStateOf<String?>(null) }
    var errorMessage by rememberSaveable { mutableStateOf<String?>(null) }
    var showForgetPairingConfirmation by remember(conversationId, pairedHostIdentity) { mutableStateOf(false) }
    var forgettingPairing by remember { mutableStateOf(false) }
    val effectiveDirty = showModelParameters && parameterDirty
    val anySaving = responseStyleSaving || parameterSaving || conversationLimitsSaving || permissionSaving || forgettingPairing
    val requestLeave: (() -> Unit) -> Unit = { action -> if (!anySaving) { if (effectiveDirty) pendingDiscardAction = action else action() } }
    val requestBack = { requestLeave(onBack) }
    LaunchedEffect(anySaving, effectiveDirty) { onDismissGuardStateChange(anySaving, effectiveDirty) }
    DisposableEffect(Unit) { onDispose { onDismissGuardStateChange(false, false) } }
    LaunchedEffect(dismissAttemptTick) { if (dismissAttemptTick > 0) requestBack() }

    val scope = rememberCoroutineScope()
    val answeringWords = rememberAnsweringStrings()
    val permissionWords = rememberPermissionStrings()
    val haptics = rememberNolaHaptics()
    val answering by produceState<Answering?>(null) { value = runCatching { loadAnswering() }.getOrNull() }
    val isWebHostModel = selectedModel?.source == ModelInfo.ModelSource.WebHost
    val noModelSelected = stringResource(R.string.chat_no_model_selected)
    val saveFailed = stringResource(R.string.chat_save_failed)
    val hostRemoved = stringResource(R.string.host_roster_removed)
    val snackbarHostState = remember { SnackbarHostState() }
    val contextUsageSummary = contextUsage?.takeIf { it.maxTokens > 0 }?.let {
        "${tokenCount(it.totalTokens.toLong(), it.maxTokens.toLong())} / ${contextSize(it.maxTokens.toLong())} · ${it.usagePercent.toInt().coerceIn(0, 100)}%"
    }

    fun <T> launchRollbackSave(
        saving: Boolean, setSaving: (Boolean) -> Unit, current: T, next: T,
        setValue: (T) -> Unit, commit: suspend (T) -> Unit,
    ) {
        if (saving || next == current) return
        setValue(next); setSaving(true)
        scope.launch {
            try { commit(next) }
            catch (c: CancellationException) { setValue(current); throw c }
            catch (e: Exception) { setValue(current); errorMessage = e.localizedMessage ?: saveFailed }
            finally { setSaving(false) }
        }
    }

    LaunchedEffect(errorMessage, statusMessage) {
        val message = errorMessage ?: statusMessage ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(message)
        if (errorMessage == message) errorMessage = null
        if (statusMessage == message) statusMessage = null
    }

    if (showConversationLimits) {
        val parsedOutput = outputLimitText.trim().takeIf(String::isNotEmpty)?.toIntOrNull()
        val outputValid = outputLimitText.isBlank() || parsedOutput in ModelParameterLimits.outputTokens
        NolaAlertDialog(
            modifier = Modifier.dismissImeOnBlankTap().imePadding(),
            onDismissRequest = { if (!conversationLimitsSaving) showConversationLimits = false },
            title = { Text(stringResource(R.string.chat_conversation_limits_title)) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.chat_conversation_limits_hint), style = MaterialTheme.typography.bodySmall)
                    Spacer(Modifier.height(NolaSpacing.xs))
                    NolaTextField(
                        value = outputLimitText, onValueChange = { outputLimitText = it },
                        label = { Text(stringResource(R.string.models_max_output)) },
                        placeholder = { Text(draftParameters.maxCompletionTokens.toString()) },
                        isError = !outputValid, enabled = !conversationLimitsSaving, singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.fillMaxWidth().testTag("conversation-output-limit"),
                    )
                    conversationLimitsError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                }
            },
            dismissButton = { TextButton(onClick = { showConversationLimits = false }, enabled = !conversationLimitsSaving) { Text(stringResource(R.string.common_cancel)) } },
            confirmButton = {
                TextButton(enabled = outputValid && !conversationLimitsSaving, onClick = {
                    conversationLimitsSaving = true; conversationLimitsError = null
                    scope.launch {
                        try { onSaveGenerationOverride(ConversationGenerationOverride(null, parsedOutput)); showConversationLimits = false }
                        catch (c: CancellationException) { throw c }
                        catch (e: Exception) { conversationLimitsError = e.localizedMessage ?: saveFailed }
                        finally { conversationLimitsSaving = false }
                    }
                }) {
                    if (conversationLimitsSaving) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    else Text(stringResource(R.string.common_save))
                }
            },
        )
    }

    BackHandler(enabled = !(showModelParameters && selectedModel != null)) { requestBack() }
    pendingDiscardAction?.let { action ->
        DiscardChangesDialog(onDiscard = { pendingDiscardAction = null; action() }, onKeepEditing = { pendingDiscardAction = null })
    }

    AnimatedContent(
        targetState = showModelParameters && selectedModel != null,
        transitionSpec = { fadeIn(tween(NolaMotion.controlState)) togetherWith fadeOut(tween(NolaMotion.fast)) },
        label = "chat-more-settings-step",
    ) { showingParameters ->
        if (showingParameters && selectedModel != null) {
            key(selectedModel.selectionId) {
                ModelParametersContent(
                    modelName = selectedModel.name,
                    supportsTopK = selectedModel.source == ModelInfo.ModelSource.Local,
                    supportsStreamOutput = selectedModel.source != ModelInfo.ModelSource.WebHost,
                    parameters = draftParameters, reasoningEfforts = reasoningEfforts,
                    saving = parameterSaving, error = parameterError, draftVersion = parameterDraftVersion,
                    dismissOnSubmit = false, showBackTopBar = true, onDirtyChange = { parameterDirty = it },
                    modifier = Modifier.fillMaxSize(),
                    onDismiss = { if (!parameterSaving) { parameterDirty = false; showModelParameters = false } },
                    onReload = {
                        if (!parameterSaving) {
                            if (onReloadParameters()) { parameterError = null; parameterDraftVersion += 1 }
                            else parameterError = saveFailed
                        }
                    },
                    onUpdate = { parameters ->
                        if (!parameterSaving) {
                            parameterSaving = true; parameterError = null
                            scope.launch {
                                try {
                                    onSaveParameters(parameters)
                                    if (currentModelId == selectedModel.selectionId) { parameterDirty = false; showModelParameters = false }
                                } catch (c: CancellationException) { throw c }
                                catch (e: Exception) { if (currentModelId == selectedModel.selectionId) parameterError = e.localizedMessage ?: saveFailed }
                                finally { if (currentModelId == selectedModel.selectionId) parameterSaving = false }
                            }
                        }
                    },
                )
            }
        } else {
            Scaffold(
                containerColor = MaterialTheme.colorScheme.background,
                contentWindowInsets = WindowInsets(0),
                snackbarHost = { SnackbarHost(snackbarHostState) },
                topBar = { NolaTopAppBar(stringResource(R.string.inspector_settings), subtitle = selectedModel?.name ?: noModelSelected, onBack = requestBack) { } },
            ) { padding ->
                Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
                    Column(
                        Modifier.fillMaxWidth().widthIn(max = 840.dp).verticalScroll(rememberScrollState()).padding(NolaSpacing.lg),
                        verticalArrangement = Arrangement.spacedBy(NolaSpacing.mxl),
                    ) {
                        NolaGroup {
                            NolaValueRow(
                                stringResource(R.string.chat_open_context_settings), contextUsageSummary.orEmpty(),
                                { requestLeave(onOpenContextSettings) }, Modifier.testTag("chat-settings-context"), opensPage = true,
                            )
                        }

                        NolaGroup(stringResource(R.string.chat_model_output)) {
                            val styles = answering?.styles.orEmpty()
                            val forAll = styles.firstOrNull { it.id == answering?.style }?.name?.let { " · $it" }.orEmpty()
                            NolaChoiceRow(
                                answeringWords("style"), localResponseStyle, listOf(null to answeringWords("sameAsAll") + forAll) + styles.map { it.id to it.name },
                                { next -> launchRollbackSave(responseStyleSaving, { responseStyleSaving = it }, localResponseStyle, next, { localResponseStyle = it }, onResponseStyleChange) },
                                Modifier.testTag("chat-settings-style"), enabled = !responseStyleSaving, optionTag = { "chat-settings-style.${it ?: "all"}" },
                            )
                            NolaGroupDivider()
                            NolaValueRow(
                                stringResource(R.string.models_max_output), java.text.NumberFormat.getIntegerInstance().format(generationOverride.maxOutputTokens ?: draftParameters.maxCompletionTokens),
                                { conversationLimitsError = null; showConversationLimits = true }, Modifier.testTag("chat-conversation-generation-limits"),
                                enabled = conversationId != null && selectedModel != null && ConversationGenerationOverride.modelKeyOrNull(selectedModel) != null && !anySaving,
                                opensPage = true,
                            )
                            NolaGroupDivider()
                            NolaValueRow(
                                stringResource(R.string.chat_model_defaults_entry), "",
                                {
                                    if (onReloadParameters()) { parameterError = null; parameterDraftVersion += 1; showModelParameters = true }
                                    else errorMessage = saveFailed
                                },
                                Modifier.testTag("chat-model-defaults"), enabled = selectedModel != null && !anySaving,
                                detail = stringResource(R.string.chat_model_defaults_scope), opensPage = true,
                            )
                        }

                        Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                            Text(permissionWords("mode.label"), Modifier.padding(start = NolaSpacing.xs), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelMedium)
                            NolaSlidingTabs(
                                items = AndroidAgentPermissionMode.entries, selected = localPermissionMode, enabled = !permissionSaving,
                                title = { permissionWords.mode(it) }, tag = { "permission-mode-${it.wireValue}" },
                            ) { mode ->
                                haptics.selection()
                                launchRollbackSave(permissionSaving, { permissionSaving = it }, localPermissionMode, mode, { localPermissionMode = it }, onPermissionModeChange)
                            }
                            GroupNote(permissionWords.explain(localPermissionMode))
                        }

                        if (pairedHostIdentity.isNotBlank()) Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                            NolaGroup(stringResource(R.string.chat_host_pairing_identity)) {
                                if (isWebHostModel) {
                                    NolaToggleRow(
                                        stringResource(R.string.chat_hybrid_device_tools), hybridDeviceToolsEnabled, onHybridDeviceToolsChange,
                                        modifier = Modifier.testTag("chat-hybrid-device-tools"), detail = stringResource(R.string.chat_hybrid_device_tools_hint),
                                    )
                                    if (hybridDeviceToolsEnabled) listOf(
                                        "files" to R.string.chat_hybrid_files, "clipboard" to R.string.chat_hybrid_clipboard,
                                        "location" to R.string.chat_hybrid_location, "calendar" to R.string.chat_hybrid_calendar,
                                        com.nola.core.AndroidConversationDataTools.CAPABILITY to R.string.chat_metric_data_sources,
                                    ).forEach { (capability, labelRes) ->
                                        val ids = if (capability == "files") listOf("files_read", "files_write") else listOf(capability)
                                        NolaGroupDivider()
                                        NolaToggleRow(
                                            stringResource(labelRes), ids.all { it in hybridDeviceCapabilities },
                                            onCheckedChange = { selected -> ids.forEach { onHybridDeviceCapabilityChange(it, selected) } },
                                            modifier = Modifier.testTag("chat-hybrid-$capability"),
                                        )
                                    }
                                    hostComputerUseStatus?.let { NolaGroupDivider(); HostComputerUseStatusRow(it) }
                                    hostNativeBrowserStatus?.let { NolaGroupDivider(); HostNativeBrowserStatusRow(it) }
                                    NolaGroupDivider()
                                }
                                Row(
                                    Modifier.fillMaxWidth().clickable(enabled = !anySaving, role = Role.Button) { showForgetPairingConfirmation = true }
                                        .heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
                                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
                                ) {
                                    Text(stringResource(R.string.chat_host_pairing_forget), Modifier.weight(1f), MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
                                    Text(pairedHostIdentity.takeLast(12), style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                            if (isWebHostModel) GroupNote(stringResource(R.string.chat_execution_host_footer))
                            if (showForgetPairingConfirmation) ForgetHostPairingDialog(
                                onConfirm = {
                                    showForgetPairingConfirmation = false
                                    if (!forgettingPairing) {
                                        forgettingPairing = true
                                        scope.launch {
                                            try { onForgetHostPairing(pairedHostIdentity); statusMessage = hostRemoved }
                                            catch (cancelled: CancellationException) { throw cancelled }
                                            catch (_: Exception) { errorMessage = saveFailed }
                                            finally { forgettingPairing = false }
                                        }
                                    }
                                },
                                onDismiss = { showForgetPairingConfirmation = false },
                            )
                        }
                        Spacer(Modifier.height(NolaSpacing.xxl))
                    }
                }
            }
        }
    }

}

/** Belongs to the group above it. */
@Composable
private fun GroupNote(text: String) = Text(
    text, Modifier.padding(horizontal = NolaSpacing.xs), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
)

@Composable
private fun HostBridgeStatusRow(title: String, statusText: String, connected: Boolean, capacityText: String, primaryHostId: String?) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(NolaSpacing.md),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium)
            Text(listOfNotNull(capacityText, primaryHostId).joinToString(" · "), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Text(statusText, style = MaterialTheme.typography.labelMedium, color = if (connected) NolaColors.success else MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun HostComputerUseStatusRow(status: HostComputerUseStatus) = HostBridgeStatusRow(
    title = stringResource(R.string.chat_computer_use_host),
    statusText = stringResource(when {
        !status.featureEnabled -> R.string.chat_computer_use_disabled
        !status.tokenConfigured -> R.string.chat_computer_use_token_missing
        status.connected -> R.string.chat_computer_use_connected
        else -> R.string.chat_computer_use_disconnected
    }),
    connected = status.connected,
    capacityText = stringResource(R.string.chat_computer_use_capacity, status.hosts.size, status.tools.size),
    primaryHostId = status.hosts.firstOrNull()?.hostId,
)

@Composable
private fun HostNativeBrowserStatusRow(status: HostNativeBrowserStatus) = HostBridgeStatusRow(
    title = stringResource(R.string.chat_native_browser_host),
    statusText = stringResource(when {
        !status.tokenConfigured -> R.string.chat_native_browser_token_missing
        status.connected -> R.string.chat_native_browser_connected
        else -> R.string.chat_native_browser_disconnected
    }),
    connected = status.connected,
    capacityText = stringResource(R.string.chat_native_browser_capacity, status.hosts.size, status.pendingCommands, status.inFlightCommands),
    primaryHostId = status.hosts.firstOrNull()?.hostId,
)
