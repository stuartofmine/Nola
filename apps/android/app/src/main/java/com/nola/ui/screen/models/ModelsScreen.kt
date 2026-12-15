package com.nola.ui.screen.models

import com.nola.ui.components.NolaListTab
import com.nola.ui.components.NolaListTabs
import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.components.ForgetHostPairingDialog
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.width
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.stateDescription

import android.content.Intent
import android.net.Uri
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Surface
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import com.nola.ui.components.NolaRadioOption
import com.nola.ui.components.NolaIconButton
import com.nola.ui.components.NolaSwitch
import com.nola.ui.components.NolaDisclosureBar
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import com.nola.domain.model.RemoteModelEndpointURL
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.remote.dto.MessagingStatusDto
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ChatOutputTokenField
import com.nola.domain.model.ModelWireProtocol
import com.nola.llm.local.DeviceModelCatalog
import com.nola.llm.local.DeviceModelCatalogEntry
import com.nola.llm.local.DeviceModelFit
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.ModelParametersSheet
import com.nola.ui.components.SmoothStreamingMarkdownRenderer
import com.nola.ui.components.DiscardChangesDialog
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaCardCompact
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.NolaPage
import com.nola.ui.components.NolaPageHeader
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSectionTitle
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.rememberNolaHaptics

internal const val MODEL_ROW_TEST_TAG_PREFIX = "models.row."
internal const val MODEL_ROW_COPY_TEST_TAG_PREFIX = "models.row.copy."
internal const val MODEL_ROW_ACTIONS_TEST_TAG_PREFIX = "models.row.actions."
internal const val MODEL_API_CONNECTION_TEST_TAG = "models.connection.api"
internal const val MODEL_HOST_MESSAGING_CARD_TEST_TAG = "models.host.messaging.card"
internal const val MODEL_HOST_MESSAGING_MANAGE_TEST_TAG = "models.host.messaging.manage"
internal const val MODEL_HOST_CONNECTION_TEST_TAG = "models.connection.host"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ModelsScreen(
    viewModel: ModelsViewModel = hiltViewModel(),
    openHost: Boolean = false,
    onBack: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val manageHostModels = {
        viewModel.openHostMessagingManagement("/models?tab=api") { target ->
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(target))) }
                .onFailure { viewModel.reportHostManagementLaunchFailure(it) }
        }
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var sourceTab by rememberSaveable { mutableStateOf(if (openHost) 2 else 0) }
    var confirmDisconnectAddress by rememberSaveable { mutableStateOf<String?>(null) }
    var showWebHostSheet by rememberSaveable { mutableStateOf(false) }
    var prefillHostUrl by rememberSaveable { mutableStateOf<String?>(null) }
    var prefillHostId by rememberSaveable { mutableStateOf<String?>(null) }
    var hostDetailSheetTab by rememberSaveable { mutableStateOf<Int?>(null) }
    var renameTargetHostId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameHostDraft by rememberSaveable { mutableStateOf("") }
    var capabilityTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var capabilityError by rememberSaveable { mutableStateOf<String?>(null) }
    var savingCapabilities by remember { mutableStateOf(false) }
    var modelToDeleteId by rememberSaveable { mutableStateOf<String?>(null) }
    val allKnownModels = state.configuredApiModels + state.installedLocalModels + state.officialModels
    val capabilityTarget = capabilityTargetId?.let { id -> allKnownModels.firstOrNull { it.selectionId == id } }
    val modelToDelete = modelToDeleteId?.let { id -> allKnownModels.firstOrNull { it.selectionId == id } }

    modelToDelete?.let { model ->
        com.nola.ui.components.NolaAlertDialog(
            onDismissRequest = { modelToDeleteId = null },
            title = { Text(stringResource(R.string.common_delete)) },
            text = { Text(stringResource(R.string.ui_delete_model_message, model.name)) },
            confirmButton = {
                Button(
                    onClick = { viewModel.deleteModel(model); modelToDeleteId = null },
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaDestructiveButtonColors(),
                    border = com.nola.ui.components.nolaDestructiveButtonBorder(),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = { TextButton(onClick = { modelToDeleteId = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    if (confirmDisconnectAddress != null && confirmDisconnectAddress == state.webHostUrl) {
        ForgetHostPairingDialog(
            onConfirm = { confirmDisconnectAddress = null; viewModel.disconnectWebHost() },
            onDismiss = { confirmDisconnectAddress = null }
        )
    }

    if (showWebHostSheet) {
        HostPairingSheet(
            initialUrl = prefillHostUrl,
            initialHostId = prefillHostId,
            onDismiss = {
                showWebHostSheet = false
                prefillHostUrl = null
                prefillHostId = null
            },
            viewModel = viewModel
        )
    }

    renameTargetHostId?.let { targetId ->
        val targetHost = state.savedWebHosts.firstOrNull { it.id == targetId }
        if (targetHost != null) {
            com.nola.ui.components.NolaAlertDialog(
                onDismissRequest = { renameTargetHostId = null },
                title = { Text(stringResource(R.string.host_roster_rename_title)) },
                text = {
                    OutlinedTextField(
                        value = renameHostDraft,
                        onValueChange = { renameHostDraft = it },
                        singleLine = true,
                        label = { Text(stringResource(R.string.host_roster_rename_label)) },
                        modifier = Modifier.fillMaxWidth().testTag("models.host.rename.input"),
                    )
                },
                confirmButton = {
                    val canSaveRename = renameHostDraft.trim().isNotEmpty()
                    Button(
                        onClick = {
                            val trimmed = renameHostDraft.trim()
                            if (trimmed.isNotEmpty()) {
                                viewModel.renameSavedWebHost(targetHost.id, trimmed)
                            }
                            renameTargetHostId = null
                        },
                        enabled = canSaveRename,
                        colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                        border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = canSaveRename),
                        elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    ) {
                        Text(stringResource(R.string.common_save))
                    }
                },
                dismissButton = {
                    TextButton(onClick = { renameTargetHostId = null }) {
                        Text(stringResource(R.string.common_cancel))
                    }
                },
            )
        }
    }

    hostDetailSheetTab?.let { initialTab ->
        val activeHost = state.savedWebHosts.firstOrNull { it.id == state.activeWebHostId }
        val hostName = activeHost?.displayName?.takeIf { it.isNotBlank() }
            ?: state.webHostUrl.ifBlank { stringResource(R.string.models_web_host) }
        val profiles = state.hostModelProfiles.ifEmpty {
            state.hostModelNames.map { name ->
                com.nola.data.remote.dto.HostModelProfileDto(
                    profileId = name,
                    displayName = name,
                    modelName = name,
                )
            }
        }
        com.nola.ui.components.HostWorkspaceAndModelsSheet(
            directoryHostKey = state.workspaceGeneration.takeIf { state.switchingWebHostId == null },
            hostDisplayName = hostName,
            hostOnline = state.activeHostOnline,
            initialTab = initialTab,
            currentWorkspaceRoot = state.hostWorkspaceRoot,
            isScratchWorkspace = state.hostIsScratchWorkspace,
            listing = state.hostWorkspaceListing,
            loading = state.hostWorkspaceLoading,
            switching = false,
            error = state.hostWorkspaceError,
            hostModels = profiles,
            hostDefaultModelName = state.hostDefaultModelName ?: state.hostModelNames.firstOrNull(),
            activeHostModelOverride = null,
            onBrowse = { path -> viewModel.browseActiveHostWorkspaceDirectories(path) },
            onSelectWorkspace = null,
            onSelectModel = null,
            onManageHostModels = {
                hostDetailSheetTab = null
                manageHostModels()
            },
            onDismiss = {
                hostDetailSheetTab = null
                viewModel.clearHostWorkspaceError()
            },
        )
    }

    state.editingApiConfig?.let { editing ->
        EndpointConfigSheet(
            currentEndpoint = editing.endpoint,
            currentApiKey = editing.apiKey,
            currentModel = editing.model,
            currentWireProtocol = editing.wireProtocol,
            saving = state.savingEndpoint,
            error = state.endpointSaveError,
            onSave = { endpoint, key, model, protocol ->
                viewModel.saveApiEndpoint(endpoint, key, model, protocol) {
                    viewModel.dismissEditApiModel()
                }
            },
            onDismiss = { if (!state.savingEndpoint) viewModel.dismissEditApiModel() },
        )
    }

    capabilityTarget?.let { target ->
        ModelExecutionCapabilitiesSheet(
            model = target,
            saving = savingCapabilities,
            error = capabilityError,
            onSave = { capabilities ->
                savingCapabilities = true
                capabilityError = null
                viewModel.saveExecutionCapabilities(target, capabilities) { error ->
                    savingCapabilities = false
                    capabilityError = error
                    if (error == null) capabilityTargetId = null
                }
            },
            onDismiss = { if (!savingCapabilities) capabilityTargetId = null },
        )
    }

    if (state.showParameters) {
        state.parameterTarget?.let { target ->
            ModelParametersSheet(
                modelName = target.name,
                supportsTopK = target.source == ModelInfo.ModelSource.Local,
                supportsStreamOutput = target.source != ModelInfo.ModelSource.WebHost,
                parameters = state.parameters,
                reasoningEfforts = state.parameterSnapshot?.reasoningEfforts.orEmpty(),
                onUpdate = { viewModel.updateParameters(it) },
                saving = state.savingParameters,
                error = state.parameterError,
                draftVersion = state.parameterEditorVersion,
                onReload = viewModel::reloadParameters,
                dismissOnSubmit = false,
                onDismiss = {
                    viewModel.closeParameters()
                }
            )
        }
    }

    state.modelTestTarget?.let { target ->
        ModelInferenceTestSheet(
            model = target,
            prompt = state.modelTestPrompt,
            output = state.modelTestOutput,
            running = state.modelTestRunning,
            firstTokenMs = state.modelTestFirstTokenMs,
            totalMs = state.modelTestTotalMs,
            error = state.modelTestError,
            onPromptChange = viewModel::updateModelTestPrompt,
            onRun = viewModel::runModelTest,
            onStop = viewModel::stopModelTest,
            onDismiss = viewModel::closeModelTest,
        )
    }

    NolaPage(modifier = Modifier.imePadding(), scrollKey = sourceTab) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (onBack != null) {
                IconButton(
                    onClick = onBack,
                    modifier = Modifier.size(48.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(38.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = stringResource(R.string.common_back),
                            modifier = Modifier.size(19.dp),
                        )
                    }
                }
            }
            NolaPageHeader(
                title = stringResource(R.string.models_title),
                subtitle = stringResource(R.string.models_subtitle),
                compactTrailing = true,
                modifier = Modifier.weight(1f),
            ) {
                val refreshLabel = stringResource(R.string.common_refresh)
                val loadingLabel = stringResource(R.string.models_loading)
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    if (sourceTab == 2) {
                        val addHostLabel = stringResource(R.string.host_add_button)
                        NolaIconButton(
                            label = addHostLabel,
                            onClick = {
                                prefillHostUrl = null
                                prefillHostId = null
                                showWebHostSheet = true
                            },
                            modifier = Modifier
                                .size(48.dp)
                                .testTag("models.host.add"),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(38.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    painter = androidx.compose.ui.res.painterResource(R.drawable.nola_plus),
                                    contentDescription = addHostLabel,
                                    modifier = Modifier.size(18.dp),
                                    tint = MaterialTheme.colorScheme.onSurface,
                                )
                            }
                        }
                    }
                    NolaIconButton(
                        label = refreshLabel,
                        onClick = { viewModel.loadModels() },
                        enabled = !state.isLoading,
                        modifier = Modifier
                            .size(48.dp)
                            .testTag("models.refresh")
                            .semantics {
                                contentDescription = refreshLabel
                                if (state.isLoading) stateDescription = loadingLabel
                            },
                    ) {
                        Box(
                            modifier = Modifier
                                .size(38.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            if (state.isLoading) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = MaterialTheme.colorScheme.primary,
                                    trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.28f),
                                    strokeCap = StrokeCap.Round,
                                )
                            } else {
                                Icon(
                                    Icons.Filled.Refresh,
                                    contentDescription = null,
                                    modifier = Modifier.size(19.dp),
                                    tint = MaterialTheme.colorScheme.onSurface,
                                )
                            }
                        }
                    }
                }
            }
        }


        val tabHaptics = rememberNolaHaptics()
        val isDark = NolaColors.isDark
        NolaListTabs {
            listOf(R.string.models_service_tab, R.string.models_local_models, R.string.models_web_host).forEachIndexed { index, title ->
                NolaListTab(stringResource(title), sourceTab == index, onSelect = {
                    if (sourceTab != index) {
                        tabHaptics.selection()
                        viewModel.clearConnectionStatus()
                        sourceTab = index
                    }
                })
            }
        }
        AnimatedVisibility(
            visible = state.connectionTestResult?.isNotEmpty() == true,
            enter = nolaDisclosureEnter(),
            exit = nolaDisclosureExit(),
        ) {
            state.connectionTestResult?.takeIf { it.isNotEmpty() }?.let { result ->
                val success = state.connectionTestSucceeded != false
                val statusTint = if (success) NolaColors.success else MaterialTheme.colorScheme.error
                Row(
                modifier = Modifier
                    .fillMaxWidth().semantics { liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite }
                    .clip(RoundedCornerShape(NolaRadius.lg))
                    .background(
                        statusTint.copy(alpha = 0.08f)
                    )
                    .padding(horizontal = NolaSpacing.md, vertical = NolaSpacing.sm),
                horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                verticalAlignment = Alignment.CenterVertically
                ) {
                Icon(
                    imageVector = if (success) Icons.Filled.Check else Icons.Filled.ErrorOutline,
                    contentDescription = null,
                    tint = statusTint,
                    modifier = Modifier.size(18.dp)
                )
                Text(
                    result,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f)
                )
                IconButton(
                    onClick = viewModel::clearConnectionStatus,
                    modifier = Modifier.size(48.dp)
                ) {
                    Icon(
                        Icons.Filled.Close,
                        contentDescription = stringResource(R.string.common_close),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(17.dp)
                    )
                }
                }
            }
        }

        AnimatedContent(
            targetState = sourceTab,
            transitionSpec = {
                fadeIn(com.nola.ui.components.nolaTween(NolaMotion.controlState)) togetherWith
                    fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast))
            },
            label = "models-source-tab-body",
        ) { activeTab ->
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(NolaSpacing.xl),
            ) {
        if (activeTab == 0) {
            LaunchedEffect(Unit) { viewModel.loadChatGptPlanStatus() }
            ChatGptAccountCard(
                status = state.chatGptPlan,
                busy = state.chatGptPlanBusy,
                error = state.chatGptPlanError,
                selectedModelId = state.selectedModelId,
                onSignIn = {
                    viewModel.startChatGptSignIn { authUrl ->
                        runCatching {
                            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(authUrl)))
                        }
                    }
                },
                onReopenUrl = { authUrl ->
                    runCatching {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(authUrl)))
                    }
                },
                onCancel = viewModel::cancelChatGptSignIn,
                onRefresh = viewModel::refreshChatGptModels,
                onSignOut = viewModel::disconnectChatGptAccount,
                onSelectModel = viewModel::selectChatGptModel,
            )
            if (state.officialModels.isNotEmpty()) {
                ModelListCard(
                    title = stringResource(R.string.models_api_models),
                    models = state.officialModels,
                    selectedModelId = state.selectedModelId,
                    selectedModelSource = state.selectedModelSource,
                    activatingModelId = state.activatingModelId,
                    activatingModelSource = state.activatingModelSource,
                    onSelect = { viewModel.selectModel(it) },
                    onTest = { viewModel.openModelTest(it) },
                    onParams = { viewModel.openParameters(it) },
                )
            }

            if (state.configuredApiModels.isNotEmpty()) {
                ModelListCard(
                    title = stringResource(R.string.models_configured_endpoint_models),
                    models = state.configuredApiModels,
                    selectedModelId = state.selectedModelId,
                    selectedModelSource = state.selectedModelSource,
                    activatingModelId = state.activatingModelId,
                    activatingModelSource = state.activatingModelSource,
                    onSelect = { viewModel.selectModel(it) },
                    onEdit = { viewModel.openEditApiModel(it) },
                    onDeleteLocal = { modelToDeleteId = it.selectionId },
                    onTest = { viewModel.openModelTest(it) },
                    onParams = { viewModel.openParameters(it) },
                    onCapabilities = { capabilityError = null; capabilityTargetId = it.selectionId },
                )
            }

            val hasConfiguredApiModels = state.officialModels.isNotEmpty() || state.configuredApiModels.isNotEmpty()
            var showAddApiForm by rememberSaveable(hasConfiguredApiModels) { mutableStateOf(!hasConfiguredApiModels) }
            NolaCard {
                if (hasConfiguredApiModels) {
                    NolaDisclosureBar(
                        title = stringResource(R.string.models_add_api_model),
                        expanded = showAddApiForm,
                        onToggle = { showAddApiForm = !showAddApiForm },
                        modifier = Modifier.testTag(MODEL_API_CONNECTION_TEST_TAG),
                    )
                    AnimatedVisibility(
                        visible = showAddApiForm,
                        enter = nolaDisclosureEnter(),
                        exit = nolaDisclosureExit(),
                    ) {
                        EndpointConfigFields(
                            initialEndpoint = "", initialApiKey = "", initialModel = "",
                            initialWireProtocol = ModelWireProtocol.ChatCompletions,
                            saving = state.savingEndpoint, error = state.endpointSaveError, draft = viewModel.connectionDraft,
                            onSave = { endpoint, key, model, protocol -> viewModel.saveApiEndpoint(endpoint, key, model, protocol) }
                        )
                    }
                } else {
                    NolaSectionTitle(icon = Icons.Filled.Add, title = stringResource(R.string.models_add_api_model))
                    EndpointConfigFields(
                        initialEndpoint = "", initialApiKey = "", initialModel = "",
                        initialWireProtocol = ModelWireProtocol.ChatCompletions,
                        saving = state.savingEndpoint, error = state.endpointSaveError, draft = viewModel.connectionDraft,
                        onSave = { endpoint, key, model, protocol -> viewModel.saveApiEndpoint(endpoint, key, model, protocol) }
                    )
                }
            }

            ModelConnectionsSection(state, viewModel::loadConnectionInventory, connectHost = {
                sourceTab = 2
                showWebHostSheet = true
            }, manageHost = manageHostModels)
        }
        if (activeTab == 1) {
            var cleanup by remember { mutableStateOf<com.nola.llm.local.DeviceModelStore.UnlistedFile?>(null) }
            state.unlistedFiles.forEach { file ->
                val size = android.text.format.Formatter.formatFileSize(context, file.size)
                TextButton(onClick = { cleanup = file }) {
                    Text(stringResource(R.string.model_unlisted_file, file.name, size))
                }
            }
            cleanup?.let { file ->
                com.nola.ui.components.NolaAlertDialog(
                    onDismissRequest = { cleanup = null },
                    title = { Text(stringResource(R.string.common_delete)) },
                    text = { Text(stringResource(R.string.model_unlisted_file, file.name,
                        android.text.format.Formatter.formatFileSize(context, file.size))) },
                    confirmButton = {
                        TextButton(onClick = { cleanup = null; viewModel.deleteUnlisted(file) }) {
                            Text(stringResource(R.string.common_delete))
                        }
                    },
                    dismissButton = {
                        TextButton(onClick = { cleanup = null }) { Text(stringResource(R.string.common_cancel)) }
                    },
                )
            }
            if (state.installedLocalModels.isNotEmpty()) {
                ModelListCard(
                    title = stringResource(R.string.models_local_models),
                    models = state.installedLocalModels,
                    selectedModelId = state.selectedModelId,
                    selectedModelSource = state.selectedModelSource,
                    activatingModelId = state.activatingModelId,
                    activatingModelSource = state.activatingModelSource,
                    runningLocalModelId = state.runningLocalModelId,
                    onSelect = { viewModel.selectModel(it) },
                    onStartLocal = { model ->
                        if (state.runningLocalModelId == model.id) viewModel.stopLocalModel()
                        else viewModel.startLocalModel(model)
                    },
                    onDeleteLocal = { modelToDeleteId = it.selectionId },
                    onTest = { viewModel.openModelTest(it) },
                    onParams = { viewModel.openParameters(it) }
                )
            }

            val deviceRamBytes = remember(context) { DeviceModelCatalog.deviceTotalRamBytes(context) }
            val localSearchScope = rememberCoroutineScope()
            var localSearchQuery by rememberSaveable { mutableStateOf("") }
            var localSearching by remember { mutableStateOf(false) }
            var remoteLocalEntries by remember { mutableStateOf<List<DeviceModelCatalogEntry>>(emptyList()) }
            var localSearchError by remember { mutableStateOf<String?>(null) }
            var localSearchJob by remember { mutableStateOf<Job?>(null) }
            val localSearchEmptyMsg = stringResource(R.string.models_local_search_empty)
            val customUrlPublisher = stringResource(R.string.models_custom_url_publisher)
            fun triggerLocalSearch(source: LocalModelDownloadSource = state.downloadSource) {
                val q = localSearchQuery.trim()
                localSearchJob?.cancel()
                if (q.isEmpty()) {
                    remoteLocalEntries = emptyList()
                    localSearchError = null
                    localSearching = false
                    return
                }
                if (isDirectGgufUrlQuery(q)) {
                    val fileName = q.substringAfterLast('/').substringBefore('?').ifBlank { "custom.gguf" }
                    val cleanId = fileName.removeSuffix(".gguf").lowercase().replace(Regex("[^a-z0-9._-]+"), "-")
                    remoteLocalEntries = listOf(
                        DeviceModelCatalogEntry(
                            id = "custom-$cleanId",
                            displayName = fileName.removeSuffix(".gguf"),
                            publisher = customUrlPublisher,
                            quantization = "GGUF",
                            downloadUrl = q,
                            modelScopeUrl = q,
                            sha256 = "",
                            byteSize = 0L,
                            contextWindow = 32_768,
                            recommendedRamBytes = 4L * 1024 * 1024 * 1024,
                            recommended = false,
                        )
                    )
                    localSearchError = null
                    localSearching = false
                    return
                }
                localSearching = true
                localSearchError = null
                localSearchJob = localSearchScope.launch {
                    val currentJob = coroutineContext[Job]
                    try {
                        val found = withContext(Dispatchers.IO) { searchRemoteGgufModels(q, source) }
                        remoteLocalEntries = found
                        if (found.isEmpty()) localSearchError = localSearchEmptyMsg
                    } catch (cancelled: kotlinx.coroutines.CancellationException) {
                        throw cancelled
                    } catch (e: Exception) {
                        localSearchError = e.message?.takeIf { it.isNotBlank() } ?: localSearchEmptyMsg
                    } finally {
                        if (localSearchJob === currentJob) {
                            localSearching = false
                        }
                    }
                }
            }
            NolaCard {
                NolaSectionTitle(icon = Icons.Filled.Download, title = stringResource(R.string.models_download_models))
                Row(
                    Modifier.fillMaxWidth().selectableGroup()
                        .background(NolaColors.segmentTrack, CircleShape)
                        .then(if (isDark) Modifier.border(0.75.dp, NolaColors.hairlineBorder, CircleShape) else Modifier)
                        .padding(3.dp),
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    LocalModelDownloadSource.entries.forEach { source ->
                        val selected = state.downloadSource == source
                        Box(
                            modifier = Modifier.weight(1f).heightIn(min = 40.dp).clip(CircleShape)
                                .background(if (selected) NolaColors.segmentSelected else Color.Transparent)
                                .selectable(selected = selected, role = Role.Tab, onClick = {
                                    if (!selected) {
                                        tabHaptics.selection()
                                        viewModel.setDownloadSource(source)
                                        if (localSearchQuery.isNotBlank()) {
                                            triggerLocalSearch(source)
                                        }
                                    }
                                })
                                .padding(horizontal = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                source.label,
                                style = MaterialTheme.typography.labelMedium,
                                color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
                OutlinedTextField(
                    value = localSearchQuery,
                    onValueChange = {
                        localSearchQuery = it
                        if (it.isBlank()) {
                            localSearchJob?.cancel()
                            remoteLocalEntries = emptyList()
                            localSearchError = null
                            localSearching = false
                        }
                    },
                    placeholder = {
                        Text(
                            stringResource(R.string.models_local_search_hint),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    singleLine = true,
                    shape = CircleShape,
                    leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null, modifier = Modifier.size(18.dp)) },
                    trailingIcon = {
                        if (localSearching) {
                            CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                        } else if (localSearchQuery.isNotBlank()) {
                            val isDirectGgufUrl = isDirectGgufUrlQuery(localSearchQuery)
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                IconButton(onClick = { triggerLocalSearch() }) {
                                    Icon(
                                        if (isDirectGgufUrl) Icons.Filled.Download else Icons.Filled.Search,
                                        contentDescription = stringResource(
                                            if (isDirectGgufUrl) R.string.models_local_import_url else R.string.common_search
                                        ),
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                                IconButton(onClick = {
                                    localSearchQuery = ""
                                    remoteLocalEntries = emptyList()
                                    localSearchError = null
                                }) {
                                    Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.common_close), modifier = Modifier.size(18.dp))
                                }
                            }
                        }
                    },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { triggerLocalSearch() }),
                    modifier = Modifier.fillMaxWidth().testTag("models.local.search"),
                )
                localSearchError?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                val visibleEntries = if (remoteLocalEntries.isNotEmpty()) remoteLocalEntries else state.deviceCatalog
                visibleEntries.forEach { entry ->
                    DeviceModelCatalogRow(
                        entry = entry,
                        deviceRamBytes = deviceRamBytes,
                        installed = state.installedLocalModels.any { it.id == entry.id },
                        downloading = state.downloadingModelId == entry.id,
                        progress = state.downloadProgress,
                        downloadsBlocked = state.downloadingModelId != null,
                        onDownload = { viewModel.downloadLocalModel(entry) },
                        onCancelDownload = { viewModel.cancelLocalModelDownload() },
                    )
                }
            }

        }
        if (activeTab == 2) {
            // Full-width "Discover LAN Hosts" button + discovered hosts list
            LanHostDiscoverySection(
                searching = state.lanDiscoverySearching,
                discoveredHosts = state.discoveredLanHosts,
                onToggleScan = { viewModel.toggleLanDiscovery() },
                onPairDiscovered = { host ->
                    viewModel.stopLanDiscovery()
                    prefillHostUrl = host.origin
                    prefillHostId = host.hostId
                    showWebHostSheet = true
                },
            )

            // Active Host highlighted blue card (matching mobile prototype)
            val activeSavedHost = state.savedWebHosts.firstOrNull { it.id == state.activeWebHostId }
            val activeHostName = activeSavedHost?.displayName?.takeIf { it.isNotBlank() }
                ?: state.webHostUrl.ifBlank { stringResource(R.string.models_web_host) }
            val activeProbe = state.activeWebHostId?.let { state.hostReachability[it] }
            val isOnline = activeProbe?.online ?: state.activeHostOnline
            val latencyMs = activeProbe?.latencyMs ?: state.activeHostLatencyMs
            val transportTag = activeProbe?.transportTag
                ?: state.activeHostTransportTag
                ?: state.verifiedHostTransport?.let {
                    if (it == com.nola.data.remote.dto.VerifiedHostTransport.Tailcat) "Tailcat" else "LAN"
                }

            state.webHostModel?.let { webHostModel ->
                Text(
                    text = stringResource(R.string.host_section_current_connection),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 4.dp),
                )
                ActiveHostOverviewCard(
                    hostName = activeHostName,
                    online = isOnline,
                    transportTag = transportTag,
                    latencyMs = latencyMs,
                    workspaceRoot = state.hostWorkspaceRoot,
                    isScratchWorkspace = state.hostIsScratchWorkspace,
                    defaultModelName = state.hostDefaultModelName ?: state.hostModelNames.firstOrNull(),
                    modelCount = state.hostModelNames.size,
                    isSelected = state.selectedModelSource == ModelInfo.ModelSource.WebHost,
                    activating = state.activatingModelSource == ModelInfo.ModelSource.WebHost,
                    onActivate = { viewModel.selectModel(webHostModel) },
                    onOpenWorkspacePicker = {
                        hostDetailSheetTab = 0
                    },
                    onOpenModelsSheet = {
                        hostDetailSheetTab = 1
                    },
                    onEditConnection = {
                        prefillHostUrl = null
                        prefillHostId = null
                        showWebHostSheet = true
                    },
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TextButton(
                        enabled = !state.openingHostManagement,
                        onClick = manageHostModels,
                        modifier = Modifier.weight(1f).testTag("models.web_host.manage"),
                    ) {
                        Text(
                            stringResource(R.string.model_connections_host_manage),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    TextButton(
                        onClick = { confirmDisconnectAddress = state.webHostUrl },
                        modifier = Modifier.testTag("models.web_host.disconnect"),
                    ) {
                        Text(
                            stringResource(R.string.models_web_host_disconnect),
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            } ?: run {
                ModelActionTile(
                    title = stringResource(R.string.models_web_host),
                    modifier = Modifier.testTag(MODEL_HOST_CONNECTION_TEST_TAG),
                    subtitle = state.webHostUrl.ifBlank { stringResource(R.string.models_desktop_bridge) },
                    icon = Icons.Filled.Security,
                    tint = MaterialTheme.colorScheme.primary,
                    onClick = {
                        prefillHostUrl = null
                        prefillHostId = null
                        showWebHostSheet = true
                    },
                )
            }

            val inactiveHosts = state.savedWebHosts.filter { it.id != state.activeWebHostId }
            if (inactiveHosts.isNotEmpty()) {
                Text(
                    text = stringResource(R.string.host_section_connected_history),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 6.dp),
                )
                SavedWebHostsCard(
                    hosts = inactiveHosts,
                    reachability = state.hostReachability,
                    switchingHostId = state.switchingWebHostId,
                    onSwitch = { viewModel.switchWebHost(it) },
                    onRename = { host ->
                        renameTargetHostId = host.id
                        renameHostDraft = host.displayName
                    },
                    onRemove = { viewModel.removeSavedWebHost(it) },
                )
            }
        }
            }
        }

        }
    }

@Composable
private fun LanHostDiscoverySection(
    searching: Boolean,
    discoveredHosts: List<com.nola.data.remote.DiscoveredLanHost>,
    onToggleScan: () -> Unit,
    onPairDiscovered: (com.nola.data.remote.DiscoveredLanHost) -> Unit,
) {
    val isDark = NolaColors.isDark
    val accentBlue = com.nola.ui.components.HostAccentBlue
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Surface(
            onClick = onToggleScan,
            shape = RoundedCornerShape(999.dp),
            color = accentBlue.copy(alpha = if (isDark) 0.14f else 0.08f),
            border = BorderStroke(1.dp, accentBlue.copy(alpha = if (isDark) 0.35f else 0.28f)),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 44.dp)
                .testTag("models.host.lan_discovery"),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                if (searching) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = accentBlue,
                    )
                } else {
                    Icon(
                        painter = androidx.compose.ui.res.painterResource(R.drawable.nola_host),
                        contentDescription = null,
                        tint = accentBlue,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Spacer(Modifier.width(8.dp))
                Text(
                    text = stringResource(
                        if (searching) R.string.host_lan_discovering else R.string.host_lan_discover_button
                    ),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.Medium,
                    color = accentBlue,
                )
            }
        }

        if (discoveredHosts.isNotEmpty()) {
            Surface(
                shape = RoundedCornerShape(20.dp),
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                border = BorderStroke(1.dp, NolaColors.glassBorder),
                modifier = Modifier.fillMaxWidth().testTag("models.host.lan_results"),
            ) {
                Column(modifier = Modifier.padding(vertical = 4.dp)) {
                    discoveredHosts.forEachIndexed { idx, host ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onPairDiscovered(host) }
                                .padding(horizontal = 14.dp, vertical = 10.dp)
                                .testTag("models.host.lan_item.${host.id}"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                painter = androidx.compose.ui.res.painterResource(R.drawable.nola_host),
                                contentDescription = null,
                                tint = accentBlue,
                                modifier = Modifier.size(18.dp),
                            )
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = host.displayName,
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = host.origin,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            OutlinedButton(
                                onClick = { onPairDiscovered(host) },
                                modifier = Modifier.heightIn(min = 34.dp),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                            ) {
                                Text(
                                    text = stringResource(R.string.host_lan_pair_action),
                                    style = MaterialTheme.typography.labelMedium,
                                )
                            }
                        }
                        if (idx != discoveredHosts.lastIndex) {
                            HorizontalDivider(color = NolaColors.hairlineBorder)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ActiveHostOverviewCard(
    hostName: String,
    online: Boolean,
    transportTag: String?,
    latencyMs: Int?,
    workspaceRoot: String?,
    isScratchWorkspace: Boolean,
    defaultModelName: String?,
    modelCount: Int,
    isSelected: Boolean,
    activating: Boolean,
    onActivate: () -> Unit,
    onOpenWorkspacePicker: () -> Unit,
    onOpenModelsSheet: () -> Unit,
    onEditConnection: () -> Unit,
) {
    val isDark = NolaColors.isDark
    val accentBlue = com.nola.ui.components.HostAccentBlue
    val onlineGreen = com.nola.ui.components.HostOnlineGreen
    val statusLine = buildString {
        append(stringResource(if (online) R.string.host_status_online else R.string.host_status_offline))
        if (!transportTag.isNullOrBlank()) {
            append(" · ")
            append(transportTag)
        }
        if (online && latencyMs != null) {
            append(" · ")
            append(stringResource(R.string.host_latency_ms_format, latencyMs))
        }
    }
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = accentBlue.copy(alpha = if (isDark) 0.14f else 0.08f),
        border = BorderStroke(1.dp, accentBlue.copy(alpha = if (isDark) 0.55f else 0.45f)),
        modifier = Modifier
            .fillMaxWidth()
            .testTag("models.host.overview"),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = hostName,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(if (online) onlineGreen else MaterialTheme.colorScheme.outline)
                        )
                        Text(
                            text = statusLine,
                            style = MaterialTheme.typography.labelMedium,
                            color = if (online) onlineGreen else MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                if (!isSelected) {
                    OutlinedButton(
                        onClick = onActivate,
                        enabled = !activating,
                        modifier = Modifier.heightIn(min = 34.dp),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                    ) {
                        if (activating) {
                            CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                        } else {
                            Text(stringResource(R.string.host_use_active_button), style = MaterialTheme.typography.labelMedium)
                        }
                    }
                } else {
                    NolaBadge(
                        text = stringResource(R.string.host_roster_active_badge),
                        icon = Icons.Filled.Check,
                        tint = accentBlue,
                    )
                }
                IconButton(
                    onClick = onEditConnection,
                    modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag(MODEL_HOST_CONNECTION_TEST_TAG),
                ) {
                    Icon(
                        imageVector = Icons.Filled.Settings,
                        contentDescription = stringResource(R.string.models_web_host),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }

            HorizontalDivider(color = accentBlue.copy(alpha = 0.22f))

            // Row 1: Workspace Directory + "Switch >"
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .clickable(onClick = onOpenWorkspacePicker)
                    .padding(vertical = 4.dp)
                    .testTag("models.host.overview.workspace"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    painter = androidx.compose.ui.res.painterResource(R.drawable.nola_folder),
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.host_overview_workspace),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        if (isScratchWorkspace) {
                            NolaBadge(
                                text = stringResource(R.string.host_workspace_sandbox_badge),
                                tint = MaterialTheme.colorScheme.tertiary,
                            )
                        }
                    }
                    Text(
                        text = workspaceRoot?.takeIf { it.isNotBlank() }
                            ?: stringResource(R.string.host_workspace_sandbox_badge),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = "${stringResource(R.string.host_roster_switch)} ›",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = accentBlue,
                )
            }

            // Row 2: Host Models + "View >"
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .clickable(onClick = onOpenModelsSheet)
                    .padding(vertical = 4.dp)
                    .testTag("models.host.overview.models"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    painter = androidx.compose.ui.res.painterResource(R.drawable.nola_models),
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = stringResource(R.string.host_overview_models),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = when {
                            defaultModelName != null && modelCount > 1 ->
                                stringResource(R.string.host_models_summary_format, defaultModelName, modelCount)
                            defaultModelName != null -> defaultModelName
                            else -> stringResource(R.string.host_overview_no_models)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = "${stringResource(R.string.host_models_view_action)} ›",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    color = accentBlue,
                )
            }
        }
    }
}

@Composable
private fun formatRelativeHostTime(lastConnectedAtMs: Long): String {
    if (lastConnectedAtMs <= 0L) return ""
    val diffMs = (System.currentTimeMillis() - lastConnectedAtMs).coerceAtLeast(0L)
    val minutes = diffMs / 60_000L
    val hours = diffMs / 3_600_000L
    val days = diffMs / 86_400_000L
    return when {
        minutes < 1L -> stringResource(R.string.host_time_just_now)
        minutes < 60L -> stringResource(R.string.host_time_minutes_ago, minutes.toInt())
        hours < 24L -> stringResource(R.string.host_time_hours_ago, hours.toInt())
        days == 1L -> stringResource(R.string.host_time_yesterday)
        else -> stringResource(R.string.host_time_days_ago, days.toInt())
    }
}

@Composable
private fun SavedWebHostsCard(
    hosts: List<com.nola.data.local.datastore.SavedWebHostProfile>,
    reachability: Map<String, HostProbeStatus>,
    switchingHostId: String?,
    onSwitch: (String) -> Unit,
    onRename: (com.nola.data.local.datastore.SavedWebHostProfile) -> Unit,
    onRemove: (String) -> Unit,
) {
    val onlineGreen = com.nola.ui.components.HostOnlineGreen
    val accentBlue = com.nola.ui.components.HostAccentBlue
    Column(
        modifier = Modifier.fillMaxWidth().testTag("models.host.roster"),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        hosts.forEach { host ->
            val probe = reachability[host.id]
            val isOnline = probe?.online == true
            val isSwitching = host.id == switchingHostId
            val transportTag = probe?.transportTag ?: host.lastTransportTag
            val relativeTime = formatRelativeHostTime(host.lastConnectedAtMs)
            val statusSubtitle = if (isOnline) {
                buildString {
                    append(stringResource(R.string.host_status_online))
                    if (!transportTag.isNullOrBlank()) {
                        append(" · ")
                        append(transportTag)
                    }
                    probe?.latencyMs?.let { ms ->
                        append(" · ")
                        append(stringResource(R.string.host_latency_ms_format, ms))
                    }
                }
            } else {
                buildString {
                    append(stringResource(R.string.host_status_offline))
                    if (relativeTime.isNotBlank()) {
                        append(" · ")
                        append(relativeTime)
                    }
                }
            }

            Surface(
                shape = RoundedCornerShape(20.dp),
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                border = BorderStroke(1.dp, NolaColors.glassBorder),
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("models.host.roster.item.${host.id}"),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(
                            painter = androidx.compose.ui.res.painterResource(R.drawable.nola_host),
                            contentDescription = null,
                            tint = if (isOnline) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(20.dp),
                        )
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Text(
                                text = host.displayName,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(7.dp)
                                        .clip(CircleShape)
                                        .background(if (isOnline) onlineGreen else MaterialTheme.colorScheme.outline)
                                )
                                Text(
                                    text = statusSubtitle,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = if (isOnline) onlineGreen else MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                        Surface(
                            onClick = { if (switchingHostId == null) onSwitch(host.id) },
                            shape = RoundedCornerShape(999.dp),
                            color = if (isOnline) accentBlue.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceContainerHigh,
                            border = BorderStroke(
                                1.dp,
                                if (isOnline) accentBlue.copy(alpha = 0.45f) else NolaColors.hairlineBorder,
                            ),
                            modifier = Modifier.heightIn(min = 34.dp),
                        ) {
                            Box(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                if (isSwitching) {
                                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                } else {
                                    Text(
                                        text = stringResource(
                                            if (isOnline) R.string.host_roster_switch else R.string.host_roster_reconnect
                                        ),
                                        style = MaterialTheme.typography.labelMedium,
                                        fontWeight = FontWeight.Medium,
                                        color = if (isOnline) accentBlue else MaterialTheme.colorScheme.onSurface,
                                    )
                                }
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            painter = androidx.compose.ui.res.painterResource(R.drawable.nola_folder),
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = host.lastWorkspaceRoot?.takeIf { it.isNotBlank() }
                                ?.let { com.nola.ui.components.hostWorkspaceCompactPath(it, it) }
                                ?: host.address,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = { onRename(host) },
                            enabled = switchingHostId == null,
                            modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                        ) {
                            Icon(
                                painter = androidx.compose.ui.res.painterResource(R.drawable.nola_edit),
                                contentDescription = stringResource(R.string.host_roster_rename_title),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(15.dp),
                            )
                        }
                        Spacer(Modifier.width(4.dp))
                        IconButton(
                            onClick = { onRemove(host.id) },
                            enabled = switchingHostId == null,
                            modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Filled.Delete,
                                contentDescription = stringResource(R.string.host_roster_remove),
                                tint = MaterialTheme.colorScheme.error,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun ModelListCard(
    title: String,
    models: List<ModelInfo>,
    selectedModelId: String?,
    selectedModelSource: ModelInfo.ModelSource?,
    activatingModelId: String?,
    activatingModelSource: ModelInfo.ModelSource?,
    runningLocalModelId: String? = null,
    onSelect: (ModelInfo) -> Unit,
    onStartLocal: ((ModelInfo) -> Unit)? = null,
    onEdit: ((ModelInfo) -> Unit)? = null,
    onDeleteLocal: ((ModelInfo) -> Unit)? = null,
    onTest: ((ModelInfo) -> Unit)? = null,
    onCapabilities: ((ModelInfo) -> Unit)? = null,
    onParams: (ModelInfo) -> Unit
) {
    NolaCard {
        NolaSectionTitle(icon = Icons.AutoMirrored.Filled.List, title = title)
        val anyActivating = activatingModelId != null
        models.forEachIndexed { index, model ->
            ModelRow(
                model = model,
                isSelected = model.selectionId == selectedModelId && model.source == selectedModelSource,
                isActivating = model.selectionId == activatingModelId && model.source == activatingModelSource,
                isAnyActivating = anyActivating,
                isRunning = model.id == runningLocalModelId,
                onClick = { onSelect(model) },
                onStartLocal = onStartLocal?.let { action -> { action(model) } },
                onEdit = onEdit?.let { action -> { action(model) } },
                onDeleteLocal = onDeleteLocal?.let { action -> { action(model) } },
                onTest = onTest?.let { action -> { action(model) } },
                onCapabilities = onCapabilities?.let { action -> { action(model) } },
                onParams = { onParams(model) }
            )
            if (index != models.lastIndex) {
                HorizontalDivider(color = NolaColors.hairlineBorder)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ModelExecutionCapabilitiesSheet(
    model: ModelInfo,
    saving: Boolean,
    error: String?,
    onSave: (ModelExecutionCapabilities) -> Unit,
    onDismiss: () -> Unit,
) {
    val initial = model.executionCapabilities
    var toolCalls by remember(model.profileId) { mutableStateOf(initial.toolCalls) }
    var imageInput by remember(model.profileId) { mutableStateOf(initial.imageInput) }
    var samplingParameters by remember(model.profileId) { mutableStateOf(initial.samplingParameters) }
    var outputField by remember(model.profileId) { mutableStateOf(initial.chatOutputTokenField) }
    var showDiscardDialog by remember { mutableStateOf(false) }
    val dirty = toolCalls != initial.toolCalls || imageInput != initial.imageInput ||
        samplingParameters != initial.samplingParameters || outputField != initial.chatOutputTokenField
    val requestDismiss = { if (!saving) { if (dirty) showDiscardDialog = true else onDismiss() } }
    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = requestDismiss,
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        contentWindowInsets = { androidx.compose.foundation.layout.WindowInsets(0) },
        sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(saving, dirty) { showDiscardDialog = true }) {
        Column(
            modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(horizontal = 24.dp, vertical = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.models_execution_capabilities), style = MaterialTheme.typography.titleLarge)
            Text(model.name, style = MaterialTheme.typography.bodyMedium)
            Text(stringResource(R.string.models_execution_capabilities_hint),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            listOf(
                Triple(R.string.models_execution_tools, toolCalls, { value: Boolean -> toolCalls = value }),
                Triple(R.string.models_execution_images, imageInput, { value: Boolean -> imageInput = value }),
                Triple(R.string.models_execution_sampling, samplingParameters, { value: Boolean -> samplingParameters = value }),
            ).forEach { (label, checked, update) ->
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).toggleable(value = checked, enabled = !saving, role = Role.Switch, onValueChange = update).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(label), modifier = Modifier.weight(1f))
                    NolaSwitch(checked = checked, onCheckedChange = null, enabled = !saving)
                }
            }
            Text(stringResource(R.string.models_execution_output_field), style = MaterialTheme.typography.titleSmall)
            listOf(
                ChatOutputTokenField.Auto to stringResource(R.string.models_execution_output_auto),
                ChatOutputTokenField.MaxTokens to stringResource(R.string.models_execution_output_standard),
                ChatOutputTokenField.MaxCompletionTokens to stringResource(R.string.models_execution_output_completion),
            ).forEach { (value, label) ->
                NolaRadioOption(label = label, selected = outputField == value, enabled = !saving) {
                    outputField = value
                }
            }
            if (error != null) Text(error, color = MaterialTheme.colorScheme.error)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = requestDismiss, enabled = !saving) { Text(stringResource(R.string.common_cancel)) }
                val saveCapEnabled = (dirty || !model.executionCapabilitiesDeclared) && !saving
                Button(
                    onClick = { onSave(initial.copy(
                        toolCalls = toolCalls, imageInput = imageInput, samplingParameters = samplingParameters,
                        chatOutputTokenField = outputField,
                    )) },
                    enabled = saveCapEnabled,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveCapEnabled),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.heightIn(min = 44.dp),
                ) { Text(stringResource(R.string.common_save)) }
            }
        }
    }
    if (showDiscardDialog) {
        DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { showDiscardDialog = false })
    }
}

@Composable
private fun DeviceModelCatalogRow(
    entry: DeviceModelCatalogEntry,
    deviceRamBytes: Long,
    installed: Boolean,
    downloading: Boolean,
    progress: Float?,
    downloadsBlocked: Boolean,
    onDownload: () -> Unit,
    onCancelDownload: () -> Unit,
) {
    val fit = entry.fitForRam(deviceRamBytes)
    val fitLabel = when (fit) {
        DeviceModelFit.Best -> stringResource(R.string.models_device_fit_best)
        DeviceModelFit.Light -> stringResource(R.string.models_device_fit_light)
        DeviceModelFit.Large -> stringResource(R.string.models_device_fit_large)
    }
    val fitTint = when (fit) {
        DeviceModelFit.Best -> MaterialTheme.colorScheme.primary
        DeviceModelFit.Light -> NolaColors.success
        DeviceModelFit.Large -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Row(
        modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(entry.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                NolaBadge(text = fitLabel, tint = fitTint)
            }
            Text(
                "${DeviceModelCatalog.formatGb(entry.byteSize)} · ${entry.quantization} · ${entry.contextWindow / 1024}K",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (downloading) {
                LinearProgressIndicator(
                    progress = { progress ?: 0f },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
        when {
            installed -> NolaBadge(stringResource(R.string.models_installed), icon = Icons.Filled.Check)
            downloading -> TextButton(onClick = onCancelDownload) {
                Text(stringResource(R.string.common_cancel))
            }
            else -> TextButton(onClick = onDownload, enabled = !downloadsBlocked) {
                Text(stringResource(R.string.models_download))
            }
        }
    }
}

@Composable
fun ModelRow(
    model: ModelInfo,
    isSelected: Boolean,
    isActivating: Boolean,
    isAnyActivating: Boolean = isActivating,
    isRunning: Boolean = false,
    onClick: () -> Unit,
    onStartLocal: (() -> Unit)? = null,
    onEdit: (() -> Unit)? = null,
    onDeleteLocal: (() -> Unit)? = null,
    onTest: (() -> Unit)? = null,
    onCapabilities: (() -> Unit)? = null,
    onParams: () -> Unit
) {
    val sourceIcon = when (model.source) {
        ModelInfo.ModelSource.Cloud -> Icons.Filled.Cloud
        ModelInfo.ModelSource.Local -> Icons.Filled.Tune
        ModelInfo.ModelSource.WebHost -> Icons.Filled.Security
    }
    val sourceTint = when (model.source) {
        ModelInfo.ModelSource.Cloud -> MaterialTheme.colorScheme.primary
        ModelInfo.ModelSource.Local -> MaterialTheme.colorScheme.tertiary
        ModelInfo.ModelSource.WebHost -> NolaColors.success
    }
    val rowBackground by animateColorAsState(
        targetValue = if (isSelected) {
            MaterialTheme.colorScheme.primary.copy(alpha = 0.07f)
        } else {
            Color.Transparent
        },
        animationSpec = com.nola.ui.components.nolaTween(NolaMotion.base),
        label = "model-row-selection"
    )

    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val compact = maxWidth < 380.dp
        val hasOverflowActions = model.source != ModelInfo.ModelSource.WebHost
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .testTag(MODEL_ROW_TEST_TAG_PREFIX + model.id)
                .heightIn(min = 58.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(rowBackground)
                .clickable(enabled = !isAnyActivating) { onClick() }
                .padding(horizontal = 10.dp, vertical = 9.dp),
            verticalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 0.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(RoundedCornerShape(NolaRadius.md))
                        .background(sourceTint.copy(alpha = 0.12f)),
                    contentAlignment = Alignment.Center
                ) {
                    Icon(
                        sourceIcon,
                        contentDescription = null,
                        tint = sourceTint,
                        modifier = Modifier.size(18.dp)
                    )
                }
                Spacer(Modifier.size(NolaSpacing.sm))
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .padding(horizontal = 2.dp, vertical = 2.dp)
                        .testTag(MODEL_ROW_COPY_TEST_TAG_PREFIX + model.id)
                ) {
                    Text(
                        model.name,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                    Text(
                        when (model.source) {
                            ModelInfo.ModelSource.Cloud -> stringResource(R.string.models_cloud_detail)
                            ModelInfo.ModelSource.Local -> stringResource(R.string.models_local_detail)
                            ModelInfo.ModelSource.WebHost -> stringResource(R.string.models_web_host_detail)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
                if (!compact) {
                    Spacer(Modifier.size(NolaSpacing.sm))
                    ModelRowActions(
                        model = model,
                        isSelected = isSelected,
                        isActivating = isActivating,
                        isAnyActivating = isAnyActivating,
                        isRunning = isRunning,
                        includeOverflow = true,
                        onClick = onClick,
                        onStartLocal = onStartLocal,
                        onEdit = onEdit,
                        onDeleteLocal = onDeleteLocal,
                        onTest = onTest,
                        onCapabilities = onCapabilities,
                        onParams = onParams
                    )
                } else if (hasOverflowActions) {
                    ModelRowOverflowButton(
                        model = model,
                        isAnyActivating = isAnyActivating,
                        isRunning = isRunning,
                        onEdit = onEdit,
                        onDeleteLocal = onDeleteLocal,
                        onTest = onTest,
                        onCapabilities = onCapabilities,
                        onParams = onParams
                    )
                }
            }
            if (compact) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 46.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    ModelRowActions(
                        model = model,
                        isSelected = isSelected,
                        isActivating = isActivating,
                        isAnyActivating = isAnyActivating,
                        isRunning = isRunning,
                        includeOverflow = false,
                        onClick = onClick,
                        onStartLocal = onStartLocal,
                        onEdit = onEdit,
                        onDeleteLocal = onDeleteLocal,
                        onTest = onTest,
                        onCapabilities = onCapabilities,
                        onParams = onParams
                    )
                }
            }
        }
    }
}

@Composable
private fun ModelRowActions(
    model: ModelInfo,
    isSelected: Boolean,
    isActivating: Boolean,
    isAnyActivating: Boolean,
    isRunning: Boolean,
    includeOverflow: Boolean,
    onClick: () -> Unit,
    onStartLocal: (() -> Unit)?,
    onEdit: (() -> Unit)?,
    onDeleteLocal: (() -> Unit)?,
    onTest: (() -> Unit)?,
    onCapabilities: (() -> Unit)?,
    onParams: () -> Unit
) {
    val haptics = rememberNolaHaptics()
    val hasOverflowActions = includeOverflow && model.source != ModelInfo.ModelSource.WebHost
    Row(
        modifier = Modifier.testTag(MODEL_ROW_ACTIONS_TEST_TAG_PREFIX + model.id),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val actionState = when {
            isActivating -> 0
            isSelected -> 1
            else -> 2
        }
        AnimatedContent(
            targetState = actionState,
            transitionSpec = {
                fadeIn(com.nola.ui.components.nolaTween(NolaMotion.base)) togetherWith
                    fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast))
            },
            contentAlignment = Alignment.CenterStart,
            label = "model-row-action"
        ) { state ->
            when (state) {
                0 -> {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(15.dp),
                            strokeWidth = 2.dp,
                            color = MaterialTheme.colorScheme.primary
                        )
                        Spacer(Modifier.size(6.dp))
                        Text(
                            stringResource(R.string.models_activating),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary
                        )
                    }
                }
                1 -> {
                    NolaBadge(
                        stringResource(R.string.models_selected),
                        icon = Icons.Filled.Check,
                        tint = NolaColors.success
                    )
                }
                else -> {
                    TextButton(onClick = onClick, enabled = !isAnyActivating) {
                        Icon(Icons.Filled.Check, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.size(4.dp))
                        Text(stringResource(R.string.models_use))
                    }
                }
            }
        }
        if (model.source == ModelInfo.ModelSource.Local && onStartLocal != null) {
            TextButton(onClick = {
                if (isRunning) haptics.warning() else haptics.primaryAction()
                onStartLocal()
            }, enabled = !isAnyActivating) {
                Text(stringResource(if (isRunning) R.string.models_stop else R.string.models_start))
            }
        }
        if (hasOverflowActions) {
            ModelRowOverflowButton(
                model = model,
                isAnyActivating = isAnyActivating,
                isRunning = isRunning,
                onEdit = onEdit,
                onDeleteLocal = onDeleteLocal,
                onTest = onTest,
                onCapabilities = onCapabilities,
                onParams = onParams
            )
        }
    }
}

@Composable
private fun ModelRowOverflowButton(
    model: ModelInfo,
    isAnyActivating: Boolean,
    isRunning: Boolean,
    onEdit: (() -> Unit)?,
    onDeleteLocal: (() -> Unit)?,
    onTest: (() -> Unit)?,
    onCapabilities: (() -> Unit)?,
    onParams: () -> Unit
) {
    val haptics = rememberNolaHaptics()
    var overflowExpanded by remember(model.id) { mutableStateOf(false) }
    Box {
        IconButton(
            onClick = { overflowExpanded = true },
            enabled = !isAnyActivating,
            modifier = Modifier.size(48.dp)
        ) {
            Icon(
                Icons.Filled.MoreVert,
                contentDescription = stringResource(R.string.intelligence_more),
                tint = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
        DropdownMenu(
            expanded = overflowExpanded,
            onDismissRequest = { overflowExpanded = false }
        ) {
            if (onEdit != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.intelligence_edit)) },
                    leadingIcon = {
                        Icon(
                            androidx.compose.material.icons.Icons.Filled.Edit,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp)
                        )
                    },
                    onClick = {
                        overflowExpanded = false
                        onEdit()
                    }
                )
            }
            DropdownMenuItem(
                text = { Text(stringResource(R.string.common_parameters)) },
                leadingIcon = {
                    Icon(
                        painterResource(R.drawable.nola_settings),
                        contentDescription = null,
                        modifier = Modifier.size(18.dp)
                    )
                },
                onClick = {
                    overflowExpanded = false
                    onParams()
                }
            )
            if (onTest != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.models_inference_test)) },
                    leadingIcon = {
                        Icon(
                            painterResource(R.drawable.nola_execution),
                            contentDescription = null,
                            modifier = Modifier.size(18.dp)
                        )
                    },
                    onClick = {
                        overflowExpanded = false
                        onTest()
                    }
                )
            }
            if (onCapabilities != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.models_execution_capabilities)) },
                    leadingIcon = {
                        Icon(
                            Icons.Filled.Security,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp)
                        )
                    },
                    onClick = {
                        overflowExpanded = false
                        onCapabilities()
                    }
                )
            }
            if (onDeleteLocal != null) {
                DropdownMenuItem(
                    text = {
                        Text(
                            stringResource(R.string.common_delete),
                            color = if (!isRunning) MaterialTheme.colorScheme.error
                            else MaterialTheme.colorScheme.error.copy(alpha = 0.38f)
                        )
                    },
                    leadingIcon = {
                        Icon(
                            Icons.Filled.Delete,
                            contentDescription = null,
                            tint = if (!isRunning) MaterialTheme.colorScheme.error
                            else MaterialTheme.colorScheme.error.copy(alpha = 0.38f),
                            modifier = Modifier.size(18.dp)
                        )
                    },
                    enabled = !isRunning,
                    onClick = {
                        overflowExpanded = false
                        haptics.warning()
                        onDeleteLocal()
                    }
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelInferenceTestSheet(
    model: ModelInfo,
    prompt: String,
    output: String,
    running: Boolean,
    firstTokenMs: Long?,
    totalMs: Long?,
    error: String?,
    onPromptChange: (String) -> Unit,
    onRun: () -> Unit,
    onStop: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = onDismiss,
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Text(stringResource(R.string.models_inference_test), style = MaterialTheme.typography.titleLarge)
            Text(model.name, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                stringResource(R.string.models_inference_test_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedTextField(
                value = prompt,
                onValueChange = onPromptChange,
                label = { Text(stringResource(R.string.models_inference_test_prompt)) },
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth(),
                minLines = 3,
                enabled = !running,
            )
            val runTestEnabled = running || prompt.isNotBlank()
            Button(
                onClick = if (running) onStop else onRun,
                enabled = runTestEnabled,
                shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                colors = if (running) com.nola.ui.components.nolaDestructiveButtonColors() else com.nola.ui.components.nolaPrimaryButtonColors(),
                border = if (running) com.nola.ui.components.nolaDestructiveButtonBorder() else com.nola.ui.components.nolaPrimaryButtonBorder(enabled = runTestEnabled),
                elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                modifier = Modifier.heightIn(min = 46.dp),
            ) {
                if (running) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = com.nola.ui.components.NolaDialogTokens.destructiveContentColor,
                    )
                    Spacer(Modifier.size(8.dp))
                }
                Text(stringResource(if (running) R.string.models_stop else R.string.models_inference_test_run))
            }
            if (firstTokenMs != null || totalMs != null || output.isNotEmpty()) {
                Text(
                    listOfNotNull(
                        firstTokenMs?.let { stringResource(R.string.models_inference_test_first_token, it) },
                        totalMs?.let { stringResource(R.string.models_inference_test_total, it) },
                        output.takeIf(String::isNotEmpty)?.let {
                            stringResource(R.string.models_inference_test_characters, it.codePointCount(0, it.length))
                        },
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (error != null) {
                Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
            if (output.isNotEmpty()) {
                Text(stringResource(R.string.models_inference_test_output), style = MaterialTheme.typography.titleSmall)
                SmoothStreamingMarkdownRenderer(text = output, isStreaming = running)
            }
            Spacer(Modifier.height(NolaSpacing.lg))
        }
    }
}

@Composable
fun ModelActionTile(
    title: String,
    subtitle: String,
    icon: ImageVector,
    tint: Color,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    onClick: () -> Unit
) {
    NolaCard(modifier = modifier.clickable(enabled = enabled, onClick = onClick)) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Box(
                modifier = Modifier
                    .size(34.dp)
                    .clip(RoundedCornerShape(NolaRadius.md))
                    .background(tint.copy(alpha = 0.12f)),
                contentAlignment = Alignment.Center
            ) {
                Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
            }
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    title,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                    softWrap = true
                )
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    softWrap = true
                )
            }
            Icon(
                painterResource(R.drawable.nola_chevron),
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EndpointConfigSheet(
    currentEndpoint: String,
    currentApiKey: String,
    currentModel: String,
    currentWireProtocol: ModelWireProtocol,
    onSave: (String, String, String, ModelWireProtocol) -> Unit,
    onDismiss: () -> Unit,
    saving: Boolean = false,
    error: String? = null,
) {
    var showDiscardDialog by remember { mutableStateOf(false) }
    var editorDirty by remember { mutableStateOf(false) }
    val dirty = editorDirty
    val requestDismiss = { if (!saving) { if (dirty) showDiscardDialog = true else onDismiss() } }
    val sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(saving, dirty) { showDiscardDialog = true }

    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        onDismissRequest = requestDismiss, sheetState = sheetState) {
        Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().padding(24.dp)
            .verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(stringResource(R.string.models_endpoint_sheet_title), style = MaterialTheme.typography.titleLarge)
            EndpointConfigFields(currentEndpoint, currentApiKey, currentModel, currentWireProtocol,
                saving = saving, error = error, onSave = onSave,
                onDirtyChange = { value -> editorDirty = value })
            TextButton(onClick = requestDismiss, enabled = !saving) { Text(stringResource(R.string.common_cancel)) }
        }
    }

    if (showDiscardDialog) {
        DiscardChangesDialog(
            onDiscard = onDismiss,
            onKeepEditing = { showDiscardDialog = false }
        )
    }
}

internal class EndpointConfigDraft(endpoint: String, key: String, model: String, protocol: ModelWireProtocol) {
    var endpoint by mutableStateOf(endpoint)
    var key by mutableStateOf(key)
    var model by mutableStateOf(model)
    var protocol by mutableStateOf(protocol)
}

internal fun searchRemoteGgufModels(
    query: String,
    source: LocalModelDownloadSource = LocalModelDownloadSource.HuggingFace,
): List<DeviceModelCatalogEntry> = when (source) {
    LocalModelDownloadSource.ModelScope -> searchModelScopeGgufModels(query)
    LocalModelDownloadSource.HuggingFace -> searchHuggingFaceGgufModels(query)
}

private fun selectPreferredGgufFile(files: List<String>): String? =
    files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) && it.contains("Q4_K_M", ignoreCase = true) }
        ?: files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) && it.contains("Q4", ignoreCase = true) }
        ?: files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) }

private fun searchHuggingFaceGgufModels(query: String): List<DeviceModelCatalogEntry> {
    val encoded = java.net.URLEncoder.encode(query.trim(), "UTF-8")
    val url = "https://huggingface.co/api/models?search=$encoded&filter=gguf&sort=downloads&direction=-1&limit=10"
    val conn = (java.net.URL(url).openConnection() as java.net.HttpURLConnection).apply {
        requestMethod = "GET"
        connectTimeout = 10_000
        readTimeout = 10_000
        setRequestProperty("Accept", "application/json")
    }
    return try {
        if (conn.responseCode !in 200..299) throw java.io.IOException("HTTP ${conn.responseCode}")
        val body = conn.inputStream.bufferedReader().use { it.readText() }
        parseHuggingFaceGgufSearchResponse(body)
    } finally {
        conn.disconnect()
    }
}

internal fun parseHuggingFaceGgufSearchResponse(body: String): List<DeviceModelCatalogEntry> {
    val arr = Json.parseToJsonElement(body).jsonArray
    return arr.mapNotNull { el ->
        val obj = el.jsonObject
        val repoId = obj["id"]?.jsonPrimitive?.content?.takeIf { it.contains("/") } ?: return@mapNotNull null
        val siblings = obj["siblings"]?.jsonArray?.mapNotNull { it.jsonObject["rfilename"]?.jsonPrimitive?.content }.orEmpty()
        val ggufFile = selectPreferredGgufFile(siblings) ?: return@mapNotNull null
        val publisher = repoId.substringBefore("/")
        val name = repoId.substringAfter("/")
        val cleanId = "hf-${repoId.lowercase().replace(Regex("[^a-z0-9._-]+"), "-")}"
        DeviceModelCatalogEntry(
            id = cleanId,
            displayName = name,
            publisher = publisher,
            quantization = ggufFile.substringAfterLast('-').removeSuffix(".gguf").take(12).ifBlank { "GGUF" },
            downloadUrl = "https://huggingface.co/$repoId/resolve/main/$ggufFile",
            modelScopeUrl = "https://modelscope.cn/models/$repoId/resolve/master/$ggufFile",
            sha256 = "",
            byteSize = 0L,
            contextWindow = 32_768,
            recommendedRamBytes = 4L * 1024 * 1024 * 1024,
            recommended = false,
        )
    }
}

internal data class RemoteRepoFile(val name: String, val sizeBytes: Long = 0L)

private fun searchModelScopeGgufModels(query: String): List<DeviceModelCatalogEntry> {
    val trimmed = query.trim()
    val searchName = if (trimmed.contains("gguf", ignoreCase = true)) trimmed else "$trimmed gguf"
    val payload = kotlinx.serialization.json.buildJsonObject {
        put("PageSize", kotlinx.serialization.json.JsonPrimitive(10))
        put("PageNumber", kotlinx.serialization.json.JsonPrimitive(1))
        put("SortBy", kotlinx.serialization.json.JsonPrimitive("Default"))
        put("Name", kotlinx.serialization.json.JsonPrimitive(searchName))
        put("SingleCriterion", kotlinx.serialization.json.JsonArray(emptyList()))
    }.toString()
    val conn = (java.net.URL("https://modelscope.cn/api/v1/dolphin/models").openConnection() as java.net.HttpURLConnection).apply {
        requestMethod = "PUT"
        doOutput = true
        connectTimeout = 10_000
        readTimeout = 10_000
        setRequestProperty("Accept", "application/json")
        setRequestProperty("Content-Type", "application/json")
    }
    return try {
        conn.outputStream.use { it.write(payload.toByteArray(Charsets.UTF_8)) }
        if (conn.responseCode !in 200..299) throw java.io.IOException("HTTP ${conn.responseCode}")
        val body = conn.inputStream.bufferedReader().use { it.readText() }
        parseModelScopeGgufSearchResponse(body, ::fetchModelScopeRepoFiles)
    } finally {
        conn.disconnect()
    }
}

private fun fetchModelScopeRepoFiles(repoId: String): List<RemoteRepoFile> {
    val url = "https://modelscope.cn/api/v1/models/$repoId/repo/files?Recursive=False"
    val conn = (java.net.URL(url).openConnection() as java.net.HttpURLConnection).apply {
        requestMethod = "GET"
        connectTimeout = 10_000
        readTimeout = 10_000
        setRequestProperty("Accept", "application/json")
    }
    return try {
        if (conn.responseCode !in 200..299) throw java.io.IOException("HTTP ${conn.responseCode}")
        val body = conn.inputStream.bufferedReader().use { it.readText() }
        parseModelScopeRepoFilesResponse(body)
    } finally {
        conn.disconnect()
    }
}

internal fun parseModelScopeRepoFilesResponse(body: String): List<RemoteRepoFile> {
    val root = Json.parseToJsonElement(body) as? JsonObject ?: return emptyList()
    val files = (root["Data"] as? JsonObject)?.get("Files") as? JsonArray ?: return emptyList()
    return files.mapNotNull { el ->
        val obj = el as? JsonObject ?: return@mapNotNull null
        val name = obj["Path"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() }
            ?: obj["Name"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() }
            ?: return@mapNotNull null
        val size = obj["Size"]?.jsonPrimitive?.content?.toLongOrNull() ?: 0L
        RemoteRepoFile(name = name, sizeBytes = size)
    }
}

internal fun parseModelScopeGgufSearchResponse(
    body: String,
    fetchRepoFiles: (String) -> List<RemoteRepoFile>,
): List<DeviceModelCatalogEntry> {
    val root = Json.parseToJsonElement(body) as? JsonObject ?: return emptyList()
    val data = root["Data"] as? JsonObject ?: return emptyList()
    val models = (data["Model"] as? JsonObject)?.get("Models") as? JsonArray
        ?: data["Models"] as? JsonArray
        ?: return emptyList()
    return models.mapNotNull { el ->
        val obj = el as? JsonObject ?: return@mapNotNull null
        val publisher = obj["Path"]?.jsonPrimitive?.content?.trim().orEmpty()
        val name = obj["Name"]?.jsonPrimitive?.content?.trim().orEmpty()
        if (publisher.isBlank() || name.isBlank()) return@mapNotNull null
        val repoId = "$publisher/$name"
        val files = fetchRepoFiles(repoId)
        val ggufFileName = selectPreferredGgufFile(files.map { it.name }) ?: return@mapNotNull null
        val ggufSize = files.firstOrNull { it.name == ggufFileName }?.sizeBytes ?: 0L
        val cleanId = "ms-${repoId.lowercase().replace(Regex("[^a-z0-9._-]+"), "-")}"
        DeviceModelCatalogEntry(
            id = cleanId,
            displayName = name,
            publisher = publisher,
            quantization = ggufFileName.substringAfterLast('-').removeSuffix(".gguf").take(12).ifBlank { "GGUF" },
            downloadUrl = "https://huggingface.co/$repoId/resolve/main/$ggufFileName",
            modelScopeUrl = "https://modelscope.cn/models/$repoId/resolve/master/$ggufFileName",
            sha256 = "",
            byteSize = ggufSize,
            contextWindow = 32_768,
            recommendedRamBytes = 4L * 1024 * 1024 * 1024,
            recommended = false,
        )
    }
}

internal fun isDirectGgufUrlQuery(query: String): Boolean {
    val q = query.trim()
    return (q.startsWith("https://", ignoreCase = true) || q.startsWith("http://", ignoreCase = true)) &&
        q.contains(".gguf", ignoreCase = true)
}

private fun discoverRemoteModels(
    endpoint: String,
    apiKey: String,
    protocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
    invalidEndpointMessage: String,
): List<String> {
    val base = endpoint.trim().trimEnd('/')
    require(RemoteModelEndpointURL.isValid(base)) { invalidEndpointMessage }
    val isAnthropic = protocol == ModelWireProtocol.Anthropic
    val modelsUrl = when {
        base.endsWith("/models") -> base
        isAnthropic && !base.endsWith("/v1") -> "$base/v1/models"
        else -> "$base/models"
    }
    val conn = (java.net.URL(modelsUrl).openConnection() as java.net.HttpURLConnection).apply {
        instanceFollowRedirects = false
        requestMethod = "GET"
        connectTimeout = 10_000
        readTimeout = 10_000
        setRequestProperty("Accept", "application/json")
        if (apiKey.isNotEmpty()) {
            if (isAnthropic) {
                setRequestProperty("x-api-key", apiKey)
                setRequestProperty("anthropic-version", "2023-06-01")
            } else {
                setRequestProperty("Authorization", "Bearer $apiKey")
            }
        }
    }
    return try {
        val code = conn.responseCode
        val stream = if (code in 200..299) conn.inputStream else conn.errorStream
        val body = stream?.bufferedReader()?.use { it.readText() }.orEmpty()
        if (code !in 200..299) {
            throw IllegalStateException("HTTP $code")
        }
        val root = Json.parseToJsonElement(body) as? JsonObject ?: return emptyList()
        val arr = root["data"] as? JsonArray ?: root["models"] as? JsonArray ?: return emptyList()
        arr.mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            obj["id"]?.jsonPrimitive?.content ?: obj["name"]?.jsonPrimitive?.content
        }.distinct().sorted()
    } finally {
        conn.disconnect()
    }
}

private data class ApiProviderPreset(
    val id: String,
    val label: String?,
    val baseUrl: String,
    val defaultModel: String,
    val protocol: ModelWireProtocol,
)

private val API_PROVIDER_PRESETS = listOf(
    ApiProviderPreset("openai", "OpenAI", "https://api.openai.com/v1", "gpt-6.2-sol", ModelWireProtocol.Responses),
    ApiProviderPreset("anthropic", "Anthropic", "https://api.anthropic.com/v1", "claude-sonnet-5-5", ModelWireProtocol.Anthropic),
    ApiProviderPreset("deepseek", "DeepSeek", "https://api.deepseek.com/v1", "deepseek-flash", ModelWireProtocol.ChatCompletions),
    ApiProviderPreset("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", "openai/gpt-6.2-sol", ModelWireProtocol.ChatCompletions),
    ApiProviderPreset("ollama", "Ollama", "http://127.0.0.1:11434/v1", "llama3.2", ModelWireProtocol.ChatCompletions),
    ApiProviderPreset("custom", null, "", "", ModelWireProtocol.ChatCompletions),
)

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun EndpointConfigFields(
    initialEndpoint: String, initialApiKey: String, initialModel: String,
    initialWireProtocol: ModelWireProtocol, saving: Boolean, error: String?,
    onSave: (String, String, String, ModelWireProtocol) -> Unit,
    onDirtyChange: (Boolean) -> Unit = {},
    draft: EndpointConfigDraft = remember { EndpointConfigDraft(initialEndpoint, initialApiKey, initialModel, initialWireProtocol) },
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var endpoint by draft::endpoint
    var key by draft::key
    var model by draft::model
    var protocol by draft::protocol
    var showApiKey by remember { mutableStateOf(false) }
    var showAdvanced by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    var discovering by remember { mutableStateOf(false) }
    var discoveredModels by remember { mutableStateOf<List<String>>(emptyList()) }
    var discoveryError by remember { mutableStateOf<String?>(null) }
    var discoveryJob by remember { mutableStateOf<Job?>(null) }
    val endpointInvalid = endpoint.isNotBlank() && !RemoteModelEndpointURL.isValid(endpoint)
    fun invalidateDiscovery() {
        discoveryJob?.cancel()
        discoveryJob = null
        discovering = false
        discoveredModels = emptyList()
        discoveryError = null
    }
    fun changeEndpoint(value: String) {
        if (value == endpoint) return
        invalidateDiscovery()
        if (endpoint.trim().trimEnd('/') != value.trim().trimEnd('/')) {
            key = ""
            showApiKey = false
        }
        endpoint = value
    }
    val selectedPresetId = remember(endpoint) {
        val trimmed = endpoint.trim().trimEnd('/')
        API_PROVIDER_PRESETS.firstOrNull { preset ->
            preset.baseUrl.isNotEmpty() && trimmed.equals(preset.baseUrl.trimEnd('/'), ignoreCase = true)
        }?.id ?: "custom"
    }
    LaunchedEffect(endpoint, key, model, protocol) {
        onDirtyChange(endpoint != initialEndpoint || key != initialApiKey || model != initialModel || protocol != initialWireProtocol)
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text(
            stringResource(R.string.models_provider_presets),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        androidx.compose.foundation.layout.FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            API_PROVIDER_PRESETS.forEach { preset ->
                val label = preset.label ?: stringResource(R.string.models_provider_custom)
                val isSelected = selectedPresetId == preset.id
                FilterChip(
                    selected = isSelected,
                    enabled = !saving,
                    shape = CircleShape,
                    colors = com.nola.ui.components.nolaChoiceChipColors(),
                    border = com.nola.ui.components.nolaChoiceChipBorder(
                        enabled = !saving,
                        selected = isSelected,
                    ),
                    onClick = {
                        if (preset.id != "custom") {
                            changeEndpoint(preset.baseUrl)
                            if (model.isBlank() || API_PROVIDER_PRESETS.any { it.defaultModel == model }) {
                                model = preset.defaultModel
                            }
                            if (protocol != preset.protocol) invalidateDiscovery()
                            protocol = preset.protocol
                        } else {
                            changeEndpoint("")
                        }
                    },
                    label = { Text(label) },
                )
            }
        }
        val fieldColors = androidx.compose.material3.OutlinedTextFieldDefaults.colors(
            unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            unfocusedBorderColor = com.nola.ui.components.NolaColors.hairlineBorder,
            focusedBorderColor = MaterialTheme.colorScheme.primary,
        )
        OutlinedTextField(
            endpoint,
            ::changeEndpoint,
            label = { Text(stringResource(R.string.models_base_url)) },
            placeholder = { Text("https://api.example.com/v1") },
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            singleLine = true,
            enabled = !saving,
            isError = endpointInvalid,
            supportingText = if (endpointInvalid) {
                { Text(stringResource(R.string.models_endpoint_invalid_url)) }
            } else null,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrect = false, imeAction = ImeAction.Next),
            keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
            modifier = Modifier.fillMaxWidth().testTag("model.setup.endpoint")
        )
        OutlinedTextField(
            key,
            {
                if (key != it) invalidateDiscovery()
                key = it
            },
            label = { Text(stringResource(R.string.models_api_key)) },
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            visualTransformation = if (showApiKey) VisualTransformation.None else PasswordVisualTransformation(),
            trailingIcon = {
                IconButton(onClick = { showApiKey = !showApiKey }, enabled = !saving) {
                    Icon(
                        imageVector = if (showApiKey) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                        contentDescription = stringResource(if (showApiKey) R.string.models_hide_secret else R.string.models_show_secret),
                    )
                }
            },
            singleLine = true,
            enabled = !saving,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrect = false, imeAction = ImeAction.Next),
            keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
            modifier = Modifier.fillMaxWidth().testTag("model.setup.key")
        )
        OutlinedTextField(
            model,
            { model = it },
            label = { Text(stringResource(R.string.models_default_model_id)) },
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            singleLine = true,
            enabled = !saving,
            keyboardOptions = KeyboardOptions(autoCorrect = false, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus(); keyboard?.hide() }),
            modifier = Modifier.fillMaxWidth().testTag("model.setup.modelID")
        )
        val discoverEmptyMsg = stringResource(R.string.models_discover_empty)
        val discoverFailedMsg = stringResource(R.string.models_discover_failed)
        val invalidEndpointMsg = stringResource(R.string.models_invalid_endpoint_url)
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedButton(
                onClick = {
                    focusManager.clearFocus()
                    keyboard?.hide()
                    discoveryJob?.cancel()
                    discovering = true
                    discoveryError = null
                    val targetEndpoint = endpoint.trim()
                    val targetKey = key.trim()
                    val targetProtocol = protocol
                    discoveryJob = scope.launch {
                        val currentJob = coroutineContext[Job]
                        fun current() = discoveryJob === currentJob && endpoint.trim() == targetEndpoint &&
                            key.trim() == targetKey && protocol == targetProtocol
                        try {
                            val found = withContext(Dispatchers.IO) {
                                discoverRemoteModels(targetEndpoint, targetKey, targetProtocol, invalidEndpointMsg)
                            }
                            if (!current()) return@launch
                            discoveredModels = found.distinct()
                            if (found.isEmpty()) {
                                discoveryError = discoverEmptyMsg
                            }
                        } catch (cancelled: kotlinx.coroutines.CancellationException) {
                            throw cancelled
                        } catch (e: Exception) {
                            if (!current()) return@launch
                            discoveryError = e.message?.takeIf { it.isNotBlank() }?.let { "$it · $discoverFailedMsg" } ?: discoverFailedMsg
                        } finally {
                            if (discoveryJob === currentJob) {
                                discovering = false
                            }
                        }
                    }
                },
                enabled = !saving && !discovering && endpoint.isNotBlank() && !endpointInvalid,
                shape = CircleShape,
                modifier = Modifier.testTag("model.setup.discover"),
            ) {
                if (discovering) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Icon(Icons.Filled.Search, contentDescription = null, modifier = Modifier.size(16.dp))
                }
                Spacer(Modifier.width(6.dp))
                Text(stringResource(if (discoveredModels.isEmpty()) R.string.models_discover else R.string.models_chatgpt_refresh))
            }
            if (discovering) {
                TextButton(onClick = { invalidateDiscovery() }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        }
        discoveryError?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (discoveredModels.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    stringResource(R.string.models_discovered_choose),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                LazyRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    items(discoveredModels, key = { it }) { id ->
                        val modelSelected = model.trim() == id
                        FilterChip(
                            selected = modelSelected,
                            onClick = { model = id },
                            shape = CircleShape,
                            colors = com.nola.ui.components.nolaChoiceChipColors(),
                            border = com.nola.ui.components.nolaChoiceChipBorder(selected = modelSelected),
                            label = { Text(id, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        )
                    }
                }
            }
        }
        NolaDisclosureBar(
            title = stringResource(R.string.models_advanced_settings),
            subtitle = when (protocol) {
                ModelWireProtocol.Responses -> stringResource(R.string.models_protocol_responses)
                ModelWireProtocol.Anthropic -> "Anthropic Messages"
                ModelWireProtocol.ChatCompletions -> stringResource(R.string.models_protocol_chat_completions)
            },
            expanded = showAdvanced,
            onToggle = { showAdvanced = !showAdvanced },
            enabled = !saving,
            modifier = Modifier.testTag("model.setup.advanced"),
        )
        AnimatedVisibility(
            visible = showAdvanced,
            enter = nolaDisclosureEnter(),
            exit = nolaDisclosureExit(),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ModelWireProtocol.entries.forEach { value ->
                    NolaRadioOption(
                        label = when (value) {
                            ModelWireProtocol.Responses -> stringResource(R.string.models_protocol_responses)
                            ModelWireProtocol.Anthropic -> "Anthropic Messages"
                            ModelWireProtocol.ChatCompletions -> stringResource(R.string.models_protocol_chat_completions)
                        },
                        selected = protocol == value,
                        enabled = !saving
                    ) {
                        if (protocol != value) invalidateDiscovery()
                        protocol = value
                    }
                }
            }
        }
        Text(stringResource(R.string.models_manual_setup_summary), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        val saveEndpointEnabled = !saving && RemoteModelEndpointURL.isValid(endpoint) && model.isNotBlank()
        Button(onClick = {
            focusManager.clearFocus(); keyboard?.hide()
            onSave(endpoint.trim(), key, model.trim(), protocol)
        },
            enabled = saveEndpointEnabled,
            shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
            colors = com.nola.ui.components.nolaPrimaryButtonColors(),
            border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = saveEndpointEnabled),
            elevation = com.nola.ui.components.nolaFlatButtonElevation(),
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("model.setup.save")) {
            if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
            else Text(stringResource(R.string.models_save_and_use))
        }
    }
}

@Composable
internal fun HostPairingSheet(
    onDismiss: () -> Unit,
    onVerified: (String) -> Unit = { onDismiss() },
    initialUrl: String? = null,
    initialHostId: String? = null,
    viewModel: ModelsViewModel = hiltViewModel()
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    WebHostConfigSheet(
        currentUrl = initialUrl?.takeIf { it.isNotBlank() } ?: state.webHostUrl,
        currentToken = if (!initialUrl.isNullOrBlank()) "" else state.webHostToken,
        currentCertificateSha256 = if (!initialUrl.isNullOrBlank()) "" else state.webHostCertificateSha256,
        initialImportedHostId = initialHostId,
        onSave = viewModel::saveWebHostConfig,
        onCancelConnection = viewModel::cancelWebHostConnection,
        onVerified = onVerified,
        onDismiss = onDismiss
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WebHostConfigSheet(
    currentUrl: String,
    currentToken: String,
    currentCertificateSha256: String,
    onSave: (String, String, String, String?, (Boolean, String) -> Unit) -> Unit,
    onDismiss: () -> Unit,
    onCancelConnection: () -> Unit = {},
    onVerified: (String) -> Unit = { onDismiss() },
    initialImportedHostId: String? = null,
) {
    var url by rememberSaveable { mutableStateOf(currentUrl) }
    var token by rememberSaveable { mutableStateOf("") }
    var certificateSha256 by rememberSaveable { mutableStateOf(currentCertificateSha256) }
    var showDiscardDialog by rememberSaveable { mutableStateOf(false) }
    var isConnecting by remember { mutableStateOf(false) }
    var connectionGeneration by remember { mutableIntStateOf(0) }
    var inlineError by rememberSaveable { mutableStateOf<String?>(null) }
    var importedSetupOrigin by rememberSaveable { mutableStateOf(initialImportedHostId?.let { currentUrl }) }
    var importedSetupHostId by rememberSaveable { mutableStateOf(initialImportedHostId) }
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    val context = androidx.compose.ui.platform.LocalContext.current
    val showCertificate = certificateSha256.isNotBlank() || Uri.parse(url.trim()).scheme.equals("https", ignoreCase = true)
    val dirty = url != currentUrl || token.isNotBlank() || certificateSha256 != currentCertificateSha256
    val canUseSavedToken = currentToken.isNotBlank() && sameWebHostDestination(currentUrl, url)
    val sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(isConnecting, dirty) { showDiscardDialog = true }
    val hasExistingConnection = currentUrl.isNotBlank() && currentToken.isNotBlank()
    val requestDismiss = { if (dirty) showDiscardDialog = true else onDismiss() }

    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = { if (!isConnecting) requestDismiss() },
        containerColor = com.nola.ui.components.NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = com.nola.ui.components.NolaDialogTokens.sheetShape,
        contentWindowInsets = { androidx.compose.foundation.layout.WindowInsets(0) },
        sheetState = sheetState
    ) {
        val focus = LocalFocusManager.current
        val keyboard = LocalSoftwareKeyboardController.current
        val tokenFocus = remember { FocusRequester() }
        val pinFocus = remember { FocusRequester() }
        val canSubmit = !isConnecting && url.isNotBlank() && (token.isNotBlank() || canUseSavedToken)
        fun submit() {
            if (isConnecting || !canSubmit) return
            focus.clearFocus()
            keyboard?.hide()
            inlineError = null
            isConnecting = true
            val generation = ++connectionGeneration
            val expectedIdentity = importedSetupOrigin?.takeIf { sameWebHostOrigin(it, url) }?.let { importedSetupHostId }
            onSave(url.trim(), webHostConnectionToken(currentUrl, currentToken, url, token), certificateSha256.trim(), expectedIdentity) { succeeded, message ->
                if (generation == connectionGeneration) {
                    isConnecting = false
                    if (succeeded) onVerified(url.trim()) else inlineError = message
                }
            }
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp.dp * 0.92f)
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 24.dp)
        ) {
            Spacer(Modifier.height(20.dp))
            Text(stringResource(R.string.models_web_host), Modifier.testTag("models.host.heading"), style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(16.dp))

            Column(
                modifier = Modifier
                    .weight(1f, fill = false)
                    .verticalScroll(rememberScrollState()).testTag("models.host.fields"),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                OutlinedButton(modifier = Modifier.fillMaxWidth(), enabled = !isConnecting, onClick = {
                    val setup = clipboard.getText()?.text?.let { WebHostConnectionSetup.decode(it) }
                    if (setup == null) inlineError = context.getString(R.string.models_web_host_invalid_setup)
                    else {
                        focus.clearFocus()
                        keyboard?.hide()
                        importedSetupOrigin = setup.origin
                        importedSetupHostId = setup.hostId
                        url = setup.origin
                        token = setup.token
                        certificateSha256 = ""
                        inlineError = null
                    }
                }) { Text(stringResource(R.string.models_web_host_paste_setup)) }

                if (!hasExistingConnection) {
                    var showSetupHelp by rememberSaveable { mutableStateOf(false) }
                    NolaDisclosureBar(
                        title = stringResource(R.string.models_web_host_setup_title),
                        expanded = showSetupHelp,
                        onToggle = { showSetupHelp = !showSetupHelp },
                    )
                    if (showSetupHelp) {
                        Column(verticalArrangement = Arrangement.spacedBy(NolaSpacing.sm)) {
                            Text(stringResource(R.string.models_web_host_setup_start))
                            Text(stringResource(R.string.models_web_host_setup_copy))
                        }
                    }
                }
                OutlinedTextField(
                    value = url,
                    enabled = !isConnecting,
                    onValueChange = {
                        if (!sameWebHostDestination(url, it)) {
                            token = ""
                            certificateSha256 = ""
                            importedSetupOrigin = null
                            importedSetupHostId = null
                        }
                        url = it
                        inlineError = null
                    },
                    label = { Text(stringResource(R.string.models_host_url)) },
                    placeholder = { Text(stringResource(R.string.models_web_host_url_placeholder)) },
                    shape = RoundedCornerShape(14.dp),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrect = false, imeAction = ImeAction.Next),
                    keyboardActions = KeyboardActions(onNext = { tokenFocus.requestFocus() }),
                    modifier = Modifier.fillMaxWidth().testTag("models.host.url"),
                    singleLine = true
                )
                var showToken by rememberSaveable { mutableStateOf(false) }
                var showAdvancedTls by rememberSaveable { mutableStateOf(certificateSha256.isNotBlank()) }
                OutlinedTextField(
                    value = token,
                    enabled = !isConnecting,
                    onValueChange = { token = it; inlineError = null },
                    label = { Text(stringResource(R.string.models_access_token)) },
                    shape = RoundedCornerShape(14.dp),
                    supportingText = if (token.isBlank()) {
                        { Text(stringResource(if (canUseSavedToken) R.string.models_host_token_keep else R.string.models_host_token_new)) }
                    } else null,
                    trailingIcon = {
                        IconButton(onClick = { showToken = !showToken }, enabled = !isConnecting) {
                            Icon(
                                imageVector = if (showToken) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                                contentDescription = stringResource(if (showToken) R.string.models_hide_secret else R.string.models_show_secret),
                            )
                        }
                    },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrect = false,
                        imeAction = if (showCertificate && showAdvancedTls) ImeAction.Next else ImeAction.Done),
                    keyboardActions = KeyboardActions(onNext = { pinFocus.requestFocus() }, onDone = { submit() }),
                    modifier = Modifier.fillMaxWidth().focusRequester(tokenFocus).testTag("models.host.token"),
                    singleLine = true,
                    visualTransformation = if (showToken) VisualTransformation.None else PasswordVisualTransformation()
                )
                if (showCertificate) {
                    NolaDisclosureBar(
                        title = stringResource(R.string.models_advanced_tls),
                        expanded = showAdvancedTls,
                        onToggle = { showAdvancedTls = !showAdvancedTls },
                        modifier = Modifier.testTag("models.host.advancedTls"),
                        enabled = !isConnecting,
                    )
                    AnimatedVisibility(
                        visible = showAdvancedTls,
                        enter = nolaDisclosureEnter(),
                        exit = nolaDisclosureExit(),
                    ) {
                        OutlinedTextField(
                            value = certificateSha256,
                            enabled = !isConnecting,
                            onValueChange = {
                                certificateSha256 = it
                                inlineError = null
                                if (it.isBlank() && !Uri.parse(url.trim()).scheme.equals("https", ignoreCase = true)) {
                                    focus.clearFocus()
                                    keyboard?.hide()
                                }
                            },
                            label = { Text(stringResource(R.string.models_certificate_sha256_optional)) },
                            supportingText = { Text(stringResource(R.string.models_certificate_sha256_help)) },
                            shape = RoundedCornerShape(14.dp),
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, autoCorrect = false, imeAction = ImeAction.Done),
                            keyboardActions = KeyboardActions(onDone = { submit() }),
                            modifier = Modifier.fillMaxWidth().focusRequester(pinFocus).testTag("models.host.certificateSha256"),
                            singleLine = true
                        )
                    }
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(20.dp))
                        .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.06f))
                        .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp))
                        .padding(NolaSpacing.md),
                    horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                    verticalAlignment = Alignment.Top
                ) {
                    Icon(
                        Icons.Filled.Security,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(20.dp)
                    )
                    Text(
                        stringResource(R.string.models_web_host_trust_explanation),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f)
                    )
                }
                Spacer(Modifier.height(6.dp))
            }

            AnimatedVisibility(visible = inlineError != null, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                inlineError?.let { message ->
                    Text(
                        message,
                        modifier = Modifier.fillMaxWidth().heightIn(max = 96.dp).verticalScroll(rememberScrollState())
                            .semantics { liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite }
                            .padding(vertical = NolaSpacing.sm).testTag("models.host.feedback"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }

            val actionRes = when {
                isConnecting -> R.string.models_web_host_checking
                !dirty && canUseSavedToken -> R.string.models_verify_again
                else -> R.string.models_save_and_verify
            }
            val cancelLabel = stringResource(if (isConnecting) R.string.models_cancel_host_verification else R.string.common_cancel)
            val onCancelClick: () -> Unit = {
                if (isConnecting) {
                    connectionGeneration++
                    onCancelConnection()
                    isConnecting = false
                } else requestDismiss()
            }
            BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                if (maxWidth < 340.dp) {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Button(
                            onClick = ::submit,
                            enabled = canSubmit,
                            shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                            colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                            border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = canSubmit),
                            elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                            modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp)
                        ) {
                            if (isConnecting) {
                                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                                Spacer(Modifier.width(6.dp))
                            }
                            Text(stringResource(actionRes), textAlign = TextAlign.Center)
                        }
                        TextButton(
                            onClick = onCancelClick,
                            modifier = Modifier.fillMaxWidth()
                        ) { Text(cancelLabel, textAlign = TextAlign.Center) }
                    }
                } else {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        TextButton(
                            onClick = onCancelClick,
                            modifier = Modifier.weight(1f)
                        ) { Text(cancelLabel, textAlign = TextAlign.Center) }
                        Button(
                            onClick = ::submit,
                            enabled = canSubmit,
                            shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                            colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                            border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = canSubmit),
                            elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                            modifier = Modifier.weight(1f).heightIn(min = 46.dp)
                        ) {
                            if (isConnecting) {
                                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                                Spacer(Modifier.width(6.dp))
                            }
                            Text(stringResource(actionRes), textAlign = TextAlign.Center)
                        }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
    if (showDiscardDialog) {
        DiscardChangesDialog(
            onDiscard = onDismiss,
            onKeepEditing = { showDiscardDialog = false }
        )
    }
}

@Composable
private fun ChatGptAccountCard(
    status: com.nola.data.local.AndroidApplicationRuntime.ChatGptPlanStatus?,
    busy: Boolean,
    error: String?,
    selectedModelId: String?,
    onSignIn: () -> Unit,
    onReopenUrl: (String) -> Unit,
    onCancel: () -> Unit,
    onRefresh: () -> Unit,
    onSignOut: () -> Unit,
    onSelectModel: (String, String) -> Unit,
) {
    val isDark = NolaColors.isDark
    val brandGreen = if (isDark) Color(0xFF10A37F) else Color(0xFF0A755A)
    val stateName = status?.state ?: "signed_out"
    NolaCard {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(36.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(brandGreen.copy(alpha = if (isDark) 0.20f else 0.12f))
                    .border(0.75.dp, brandGreen.copy(alpha = 0.28f), RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    "G",
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.Bold),
                    color = brandGreen,
                )
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    stringResource(R.string.models_chatgpt_title),
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = if (stateName == "connected" && !status?.account.isNullOrBlank()) {
                        status?.account.orEmpty()
                    } else {
                        stringResource(R.string.models_chatgpt_subtitle)
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (stateName == "connected") {
                Box(
                    Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(brandGreen)
                )
            }
        }

        if (!error.isNullOrBlank()) {
            Text(
                text = error,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }

        when (stateName) {
            "pending" -> {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                    Text(
                        stringResource(R.string.models_chatgpt_pending),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f),
                    )
                    status?.authorizationUrl?.let { url ->
                        TextButton(onClick = { onReopenUrl(url) }) {
                            Text(stringResource(R.string.models_chatgpt_reopen))
                        }
                    }
                    TextButton(onClick = onCancel) {
                        Text(stringResource(R.string.common_cancel), color = MaterialTheme.colorScheme.error)
                    }
                }
            }

            "connected" -> {
                val models = status?.models.orEmpty()
                if (models.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        models.forEach { item ->
                            val isCurrent = selectedModelId == item.id
                            val shape = RoundedCornerShape(11.dp)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(shape)
                                    .background(if (isCurrent) brandGreen.copy(alpha = 0.12f) else NolaColors.rowFill, shape)
                                    .clickable { onSelectModel(item.id, item.name) }
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    item.name,
                                    style = MaterialTheme.typography.bodyMedium.copy(
                                        fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium
                                    ),
                                    color = MaterialTheme.colorScheme.onSurface,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                if (isCurrent) {
                                    Icon(Icons.Filled.Check, contentDescription = null, tint = brandGreen, modifier = Modifier.size(18.dp))
                                } else {
                                    Text(
                                        stringResource(R.string.models_chatgpt_use),
                                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                        color = brandGreen,
                                    )
                                }
                            }
                        }
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    OutlinedButton(
                        onClick = onRefresh,
                        enabled = !busy,
                        modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                    ) {
                        Text(stringResource(R.string.models_chatgpt_refresh), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    OutlinedButton(
                        onClick = onSignOut,
                        enabled = !busy,
                        modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                    ) {
                        Text(stringResource(R.string.models_chatgpt_sign_out), color = MaterialTheme.colorScheme.error, maxLines = 1)
                    }
                }
            }

            else -> {
                Button(
                    onClick = onSignIn,
                    enabled = !busy,
                    shape = com.nola.ui.components.NolaDialogTokens.buttonShape,
                    colors = com.nola.ui.components.nolaPrimaryButtonColors(),
                    border = com.nola.ui.components.nolaPrimaryButtonBorder(enabled = !busy),
                    elevation = com.nola.ui.components.nolaFlatButtonElevation(),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp).testTag("models.chatgpt.sign_in"),
                ) {
                    if (busy) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(stringResource(R.string.models_chatgpt_sign_in_button))
                }
            }
        }
    }
}
