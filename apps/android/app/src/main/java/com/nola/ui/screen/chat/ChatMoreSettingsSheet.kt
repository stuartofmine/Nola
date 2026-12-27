package com.nola.ui.screen.chat

import androidx.activity.compose.BackHandler
import com.nola.data.local.CorePresentationPolicy
import androidx.compose.animation.*
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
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
import com.nola.ui.components.*
import kotlinx.coroutines.*

private val RESPONSE_STYLE_KEYS = listOf("professional", "casual", "playful")

private fun compactChatTokenCount(value: Int): String = when {
    value >= 1_000_000 -> "%.1fM".format(value / 1_000_000f)
    value >= 1_000 -> "%.1fK".format(value / 1_000f)
    else -> value.toString()
}

internal fun permissionModeLabel(mode: AndroidAgentPermissionMode): Int = when (mode) {
    AndroidAgentPermissionMode.WorkspaceAuto -> R.string.permission_mode_workspace_auto
    AndroidAgentPermissionMode.Cautious -> R.string.chat_permission_mode_cautious
    AndroidAgentPermissionMode.AllowAll -> R.string.chat_permission_mode_allow_all
}

internal fun permissionModeDescription(mode: AndroidAgentPermissionMode): Int = when (mode) {
    AndroidAgentPermissionMode.WorkspaceAuto -> R.string.permission_mode_workspace_auto_desc
    AndroidAgentPermissionMode.Cautious -> R.string.chat_permission_mode_cautious_detail
    AndroidAgentPermissionMode.AllowAll -> R.string.chat_permission_mode_allow_all_detail
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PermissionModeSelector(
    selected: AndroidAgentPermissionMode,
    onSelected: (AndroidAgentPermissionMode) -> Unit,
    enabled: Boolean = true,
) {
    val haptics = rememberNolaHaptics()
    Text(stringResource(R.string.chat_permission_mode), style = MaterialTheme.typography.labelMedium)
    Spacer(Modifier.height(NolaSpacing.sm))
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
        AndroidAgentPermissionMode.entries.forEachIndexed { index, mode ->
            SegmentedButton(
                enabled = enabled, selected = selected == mode,
                onClick = { if (selected != mode) haptics.selection(); onSelected(mode) },
                shape = SegmentedButtonDefaults.itemShape(index, AndroidAgentPermissionMode.entries.size),
                colors = nolaSegmentedButtonColors(),
                modifier = Modifier.weight(1f).testTag("permission-mode-${mode.wireValue}"),
            ) {
                Text(stringResource(permissionModeLabel(mode)), style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    Text(stringResource(permissionModeDescription(selected)), style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = NolaSpacing.sm))
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ChatMoreSettingsScreen(
    selectedModel: ModelInfo?,
    contextUsage: ContextUsage?,
    hostUploadedSkills: List<UploadedContent> = emptyList(),
    hostUploadedDocuments: List<UploadedContent> = emptyList(),
    hostMcpServers: List<McpServerConfig> = emptyList(),
    hostComputerUseStatus: HostComputerUseStatus? = null,
    hostNativeBrowserStatus: HostNativeBrowserStatus? = null,
    agentModeEnabled: Boolean,
    permissionMode: AndroidAgentPermissionMode,
    hybridDeviceToolsEnabled: Boolean,
    hybridDeviceCapabilities: Set<String>,
    pairedHostIdentity: String,
    autoCompactTriggerPercent: Int,
    responseStyleOverride: String?,
    uploadedSkills: List<UploadedContent> = emptyList(),
    draftParameters: ModelParameters,
    reasoningEfforts: List<String> = emptyList(),
    conversationId: String?,
    generationOverride: ConversationGenerationOverride,
    onAgentModeChange: (Boolean) -> Unit,
    onPermissionModeChange: suspend (AndroidAgentPermissionMode) -> Unit,
    onHybridDeviceToolsChange: (Boolean) -> Unit,
    onHybridDeviceCapabilityChange: (String, Boolean) -> Unit,
    onForgetHostPairing: suspend (String) -> Unit,
    onAutoCompactPercentChange: suspend (Int) -> Unit,
    onResponseStyleChange: suspend (String?) -> Unit,
    onSaveParameters: suspend (ModelParameters) -> Unit,
    onSaveGenerationOverride: suspend (ConversationGenerationOverride) -> Unit,
    onReloadParameters: () -> Boolean,
    onOpenContextSettings: () -> Unit,
    onOpenSkillLibrary: () -> Unit,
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
    var localAgentMode by rememberSaveable(agentModeEnabled) { mutableStateOf(agentModeEnabled) }
    var localPermissionMode by rememberSaveable(permissionMode) { mutableStateOf(permissionMode) }
    var permissionSaving by remember { mutableStateOf(false) }
    var localHybridDeviceTools by rememberSaveable(hybridDeviceToolsEnabled) { mutableStateOf(hybridDeviceToolsEnabled) }
    var localHybridCapabilities by remember(hybridDeviceCapabilities) { mutableStateOf(hybridDeviceCapabilities) }
    var compactSaving by remember { mutableStateOf(false) }
    var localAutoCompactPercent by remember(autoCompactTriggerPercent) { mutableIntStateOf(autoCompactTriggerPercent) }

    var pendingDiscardAction by remember { mutableStateOf<(() -> Unit)?>(null) }
    var statusMessage by rememberSaveable { mutableStateOf<String?>(null) }
    var errorMessage by rememberSaveable { mutableStateOf<String?>(null) }
    var showForgetPairingConfirmation by remember(conversationId, pairedHostIdentity) { mutableStateOf(false) }
    var forgettingPairing by remember { mutableStateOf(false) }
    var showPersonalIntelligence by rememberSaveable { mutableStateOf(false) }
    val effectiveDirty = showModelParameters && parameterDirty
    val anySaving = responseStyleSaving || parameterSaving || conversationLimitsSaving || permissionSaving || compactSaving || forgettingPairing
    val requestLeave: (() -> Unit) -> Unit = { action -> if (!anySaving) { if (effectiveDirty) pendingDiscardAction = action else action() } }
    val requestBack = { requestLeave(onBack) }
    LaunchedEffect(anySaving, effectiveDirty) { onDismissGuardStateChange(anySaving, effectiveDirty) }
    DisposableEffect(Unit) { onDispose { onDismissGuardStateChange(false, false) } }
    LaunchedEffect(dismissAttemptTick) { if (dismissAttemptTick > 0) requestBack() }

    val scope = rememberCoroutineScope()
    val responseStyleLabels = listOf(stringResource(R.string.chat_style_professional), stringResource(R.string.chat_style_casual), stringResource(R.string.chat_style_playful))
    val isWebHostModel = selectedModel?.source == ModelInfo.ModelSource.WebHost
    val noModelSelected = stringResource(R.string.chat_no_model_selected)
    val saveFailed = stringResource(R.string.chat_save_failed)
    val hostRemoved = stringResource(R.string.host_roster_removed)
    val snackbarHostState = remember { SnackbarHostState() }
    val enabledSkillCount = uploadedSkills.count { it.enabled } + hostUploadedSkills.count { it.enabled }
    val enabledMcpCount = hostMcpServers.count { it.enabled }
    val enabledDocumentCount = hostUploadedDocuments.count { it.enabled }
    val measuredContextUsage = contextUsage?.takeIf { it.maxTokens > 0 }
    val contextUsageSummary = measuredContextUsage?.let {
        "${compactChatTokenCount(it.totalTokens)} / ${compactChatTokenCount(it.maxTokens)} · ${it.usagePercent.toInt().coerceIn(0, 100)}%"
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
                    OutlinedTextField(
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
                topBar = { NolaTopAppBar(stringResource(R.string.chat_more_settings_title), subtitle = selectedModel?.name ?: noModelSelected, onBack = requestBack) { } },
            ) { padding ->
                Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.TopCenter) {
                    Column(
                        Modifier.fillMaxWidth().widthIn(max = 840.dp).verticalScroll(rememberScrollState()).padding(NolaSpacing.lg),
                        verticalArrangement = Arrangement.spacedBy(NolaSpacing.mxl),
                    ) {
                        NolaCard {
                            Column(Modifier.padding(vertical = 4.dp)) {
                                Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    Text(stringResource(R.string.chat_scope_current_conversation), style = MaterialTheme.typography.labelSmall,
                                        fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                                    Text(stringResource(R.string.chat_more_settings_desc), Modifier.fillMaxWidth().testTag("chat-settings-scope-description"),
                                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                if (pairedHostIdentity.isNotBlank()) {
                                    NolaDivider()
                                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(stringResource(R.string.chat_host_pairing_identity), Modifier.weight(1f))
                                        Text(pairedHostIdentity.takeLast(12), style = MaterialTheme.typography.labelSmall,
                                            fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                    TextButton(enabled = !anySaving, onClick = { showForgetPairingConfirmation = true }) {
                                        Text(stringResource(R.string.chat_host_pairing_forget), color = MaterialTheme.colorScheme.error)
                                    }
                                    if (showForgetPairingConfirmation) ForgetHostPairingDialog(
                                        onConfirm = {
                                            showForgetPairingConfirmation = false
                                            if (!forgettingPairing) {
                                                forgettingPairing = true
                                                scope.launch {
                                                    try {
                                                        onForgetHostPairing(pairedHostIdentity)
                                                        statusMessage = hostRemoved
                                                    } catch (cancelled: CancellationException) {
                                                        throw cancelled
                                                    } catch (_: Exception) {
                                                        errorMessage = saveFailed
                                                    } finally {
                                                        forgettingPairing = false
                                                    }
                                                }
                                            }
                                        },
                                        onDismiss = { showForgetPairingConfirmation = false },
                                    )
                                }
                            }
                        }

                        OutlinedButton(
                            onClick = { requestLeave(onOpenContextSettings) },
                            shape = NolaDialogTokens.optionShape, colors = nolaOptionButtonColors(), border = nolaOptionButtonBorder(),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Icon(Icons.Filled.Storage, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(NolaSpacing.sm))
                            Column(Modifier.weight(1f), horizontalAlignment = Alignment.Start) {
                                Text(stringResource(R.string.chat_open_context_settings), fontWeight = FontWeight.SemiBold)
                                contextUsageSummary?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                                measuredContextUsage?.let { usage ->
                                    Spacer(Modifier.height(5.dp))
                                    LinearProgressIndicator(progress = { (usage.usagePercent / 100f).coerceIn(0f, 1f) },
                                        modifier = Modifier.fillMaxWidth(), trackColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.10f))
                                }
                            }
                        }

                        NolaSectionTitle(title = stringResource(R.string.chat_model_output))
                        NolaCard {
                            val commitResponseStyle: (String?) -> Unit = { next ->
                                launchRollbackSave(responseStyleSaving, { responseStyleSaving = it }, localResponseStyle, next, { localResponseStyle = it }, onResponseStyleChange)
                            }
                            Text(stringResource(R.string.settings_response_style), style = MaterialTheme.typography.labelMedium)
                            TextButton(onClick = { commitResponseStyle(null) }, enabled = localResponseStyle != null && !responseStyleSaving) {
                                Text(stringResource(R.string.chat_use_model_default))
                            }
                            Spacer(Modifier.height(NolaSpacing.sm))
                            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
                                RESPONSE_STYLE_KEYS.forEachIndexed { index, style ->
                                    NolaChoiceFilterChip(
                                        selected = localResponseStyle == style, enabled = !responseStyleSaving,
                                        onClick = { commitResponseStyle(style) }, modifier = Modifier.heightIn(min = 48.dp),
                                        label = { Text(responseStyleLabels[index]) },
                                    )
                                }
                            }
                            Spacer(Modifier.height(NolaSpacing.md))
                            TextButton(
                                modifier = Modifier.testTag("chat-conversation-generation-limits"),
                                enabled = conversationId != null && selectedModel != null && ConversationGenerationOverride.modelKeyOrNull(selectedModel) != null && !anySaving,
                                onClick = { conversationLimitsError = null; showConversationLimits = true },
                            ) { Text(stringResource(R.string.chat_conversation_limits_title)) }
                            Text(stringResource(R.string.chat_conversation_limits_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Spacer(Modifier.height(NolaSpacing.md))
                            TextButton(
                                modifier = Modifier.testTag("chat-model-defaults"), enabled = selectedModel != null && !anySaving,
                                onClick = {
                                    if (onReloadParameters()) { parameterError = null; parameterDraftVersion += 1; showModelParameters = true }
                                    else errorMessage = saveFailed
                                },
                            ) { Text(stringResource(R.string.chat_model_defaults_entry)) }
                            Text(stringResource(R.string.chat_model_defaults_scope), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }

                        NolaSectionTitle(title = stringResource(R.string.chat_execution_context_section))
                        NolaCard {
                            ToggleRow(stringResource(R.string.settings_agent_mode), localAgentMode) { localAgentMode = it; onAgentModeChange(it) }
                            Spacer(Modifier.height(NolaSpacing.md))
                            PermissionModeSelector(localPermissionMode, onSelected = { mode ->
                                launchRollbackSave(permissionSaving, { permissionSaving = it }, localPermissionMode, mode, { localPermissionMode = it }, onPermissionModeChange)
                            }, enabled = !permissionSaving)
                            if (isWebHostModel && pairedHostIdentity.isNotBlank()) {
                                NolaDivider()
                                ToggleRow(stringResource(R.string.chat_hybrid_device_tools), localHybridDeviceTools) {
                                    localHybridDeviceTools = it; onHybridDeviceToolsChange(it)
                                }
                                Text(stringResource(R.string.chat_hybrid_device_tools_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                if (localHybridDeviceTools) {
                                    Spacer(Modifier.height(NolaSpacing.sm))
                                    listOf(
                                        "files" to R.string.chat_hybrid_files, "clipboard" to R.string.chat_hybrid_clipboard,
                                        "location" to R.string.chat_hybrid_location, "calendar" to R.string.chat_hybrid_calendar,
                                    ).forEach { (capability, labelRes) ->
                                        val ids = if (capability == "files") listOf("files_read", "files_write") else listOf(capability)
                                        ToggleRow(stringResource(labelRes), ids.all { it in localHybridCapabilities }) { selected ->
                                            val updated = localHybridCapabilities.toMutableSet()
                                            ids.forEach { id -> if (selected) updated += id else updated -= id; onHybridDeviceCapabilityChange(id, selected) }
                                            localHybridCapabilities = updated
                                        }
                                    }
                                    Text(stringResource(R.string.chat_hybrid_capabilities_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                Text(stringResource(R.string.chat_execution_host_footer), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                hostComputerUseStatus?.let { Spacer(Modifier.height(NolaSpacing.sm)); HostComputerUseStatusBlock(it) }
                                hostNativeBrowserStatus?.let { Spacer(Modifier.height(NolaSpacing.sm)); HostNativeBrowserStatusBlock(it) }
                                Spacer(Modifier.height(NolaSpacing.sm))
                            }
                            val compactOptions = CorePresentationPolicy.autoCompactPresets
                            val nextCompact = compactOptions.firstOrNull { it > localAutoCompactPercent }
                            val previousCompact = compactOptions.lastOrNull { it < localAutoCompactPercent }
                            fun selectCompact(next: Int?) {
                                if (next == null) return
                                launchRollbackSave(compactSaving, { compactSaving = it }, localAutoCompactPercent, next,
                                    { localAutoCompactPercent = it }, onAutoCompactPercentChange)
                            }
                            StepperRow(
                                label = stringResource(R.string.chat_auto_compact_trigger), value = "${localAutoCompactPercent}%",
                                incrementEnabled = !compactSaving && nextCompact != null,
                                decrementEnabled = !compactSaving && previousCompact != null,
                                onIncrement = { selectCompact(nextCompact) },
                                onDecrement = { selectCompact(previousCompact) },
                            )
                        }

                        NolaSectionTitle(title = stringResource(R.string.chat_global_libraries_title))
                        Text(stringResource(R.string.chat_global_libraries_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Spacer(Modifier.height(NolaSpacing.sm))
                        NolaCard {
                            SettingsNavigationRow(
                                Icons.Filled.GridView, stringResource(R.string.chat_open_skill_library),
                                stringResource(R.string.chat_global_libraries_summary, enabledSkillCount, enabledMcpCount, enabledDocumentCount),
                            ) { requestLeave(onOpenSkillLibrary) }
                            NolaDivider()
                            SettingsNavigationRow(Icons.Filled.Storage, stringResource(R.string.personal_intelligence_title),
                                stringResource(R.string.chat_personal_intelligence_manage_desc)) { showPersonalIntelligence = true }
                        }
                        Spacer(Modifier.height(NolaSpacing.xxl))
                    }
                }
            }
        }
    }

    if (showPersonalIntelligence) PersonalIntelligenceDialog(onDismiss = { showPersonalIntelligence = false })
}

@Composable
private fun SettingsNavigationRow(icon: ImageVector, title: String, detail: String, onClick: () -> Unit) {
    Surface(onClick = onClick, shape = RoundedCornerShape(10.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = 0f)) {
        Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Surface(shape = MaterialTheme.shapes.medium, color = MaterialTheme.colorScheme.primary.copy(alpha = 0.09f)) {
                Icon(icon, null, Modifier.padding(9.dp).size(18.dp), tint = MaterialTheme.colorScheme.primary)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                Text(detail, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun HostBridgeStatusBlock(title: String, statusText: String, connected: Boolean, capacityText: String, primaryHostId: String?) {
    Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            Text(statusText, style = MaterialTheme.typography.labelMedium, color = if (connected) NolaColors.success else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(capacityText, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        primaryHostId?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis) }
    }
}

@Composable
private fun HostComputerUseStatusBlock(status: HostComputerUseStatus) = HostBridgeStatusBlock(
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
private fun HostNativeBrowserStatusBlock(status: HostNativeBrowserStatus) = HostBridgeStatusBlock(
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

@Composable
fun StepperRow(label: String, value: String, incrementEnabled: Boolean = true, decrementEnabled: Boolean = true, onIncrement: () -> Unit, onDecrement: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xs)) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            Text(value, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        TextButton(onClick = onDecrement, enabled = decrementEnabled) { Text("−", style = MaterialTheme.typography.titleMedium) }
        TextButton(onClick = onIncrement, enabled = incrementEnabled) { Text("+", style = MaterialTheme.typography.titleMedium) }
    }
}

@Composable
fun ToggleRow(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp))
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange)
            .heightIn(min = 48.dp).padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        NolaSwitch(checked = checked, onCheckedChange = null)
    }
}
