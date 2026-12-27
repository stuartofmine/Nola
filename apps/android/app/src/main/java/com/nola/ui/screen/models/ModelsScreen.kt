package com.nola.ui.screen.models

import android.content.Intent
import android.net.Uri
import android.text.format.Formatter
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.ui.screen.failureMessageWithDetail
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.SavedWebHostProfile
import com.nola.data.remote.DiscoveredLanHost
import com.nola.data.remote.dto.HostModelProfileDto
import com.nola.data.remote.dto.VerifiedHostTransport
import com.nola.domain.model.ChatOutputTokenField
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelWireProtocol
import com.nola.data.repository.ModelProviderPreset
import com.nola.domain.model.RemoteModelEndpointURL
import com.nola.llm.local.DeviceModelCatalog
import com.nola.llm.local.DeviceModelCatalogEntry
import com.nola.llm.local.DeviceModelFit
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.llm.provider.discoverRemoteModelIdsViaCore
import com.nola.ui.components.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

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
    val openExternalUrl: (String) -> Unit = { url -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }
    val manageHostModels = {
        viewModel.openHostMessagingManagement("/models?tab=api") { target ->
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(target))) }
                .onFailure(viewModel::reportHostManagementLaunchFailure)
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
    val openHostSheet: (String?, String?) -> Unit = { url, hostId -> prefillHostUrl = url; prefillHostId = hostId; showWebHostSheet = true }

    @Composable
    fun renderModelListCard(
        title: String, models: List<ModelInfo>, runningLocalModelId: String? = null,
        onStartLocal: ((ModelInfo) -> Unit)? = null, onEdit: ((ModelInfo) -> Unit)? = null,
        onDeleteLocal: ((ModelInfo) -> Unit)? = null, onCapabilities: ((ModelInfo) -> Unit)? = null,
    ) = ModelListCard(
        title = title, models = models, selectedModelId = state.selectedModelId, selectedModelSource = state.selectedModelSource,
        activatingModelId = state.activatingModelId, activatingModelSource = state.activatingModelSource,
        runningLocalModelId = runningLocalModelId, onSelect = viewModel::selectModel, onStartLocal = onStartLocal,
        onEdit = onEdit, onDeleteLocal = onDeleteLocal, onTest = viewModel::openModelTest,
        onCapabilities = onCapabilities, onParams = viewModel::openParameters,
    )

    modelToDelete?.let { model ->
        NolaAlertDialog(
            onDismissRequest = { modelToDeleteId = null },
            title = { Text(stringResource(R.string.common_delete)) },
            text = { Text(stringResource(R.string.ui_delete_model_message, model.name)) },
            confirmButton = {
                NolaActionButton(onClick = { viewModel.deleteModel(model); modelToDeleteId = null }, destructive = true, modifier = Modifier.heightIn(min = 44.dp)) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = { TextButton(onClick = { modelToDeleteId = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    if (confirmDisconnectAddress != null && confirmDisconnectAddress == state.webHostUrl) {
        ForgetHostPairingDialog(onConfirm = { confirmDisconnectAddress = null; viewModel.disconnectWebHost() }, onDismiss = { confirmDisconnectAddress = null })
    }

    if (showWebHostSheet) {
        HostPairingSheet(
            initialUrl = prefillHostUrl, initialHostId = prefillHostId,
            onDismiss = { showWebHostSheet = false; prefillHostUrl = null; prefillHostId = null },
            viewModel = viewModel,
        )
    }

    renameTargetHostId?.let { targetId ->
        state.savedWebHosts.firstOrNull { it.id == targetId }?.let { targetHost ->
            NolaAlertDialog(
                onDismissRequest = { renameTargetHostId = null },
                title = { Text(stringResource(R.string.host_roster_rename_title)) },
                text = {
                    OutlinedTextField(
                        value = renameHostDraft, onValueChange = { renameHostDraft = it }, singleLine = true,
                        label = { Text(stringResource(R.string.host_roster_rename_label)) },
                        modifier = Modifier.fillMaxWidth().testTag("models.host.rename.input"),
                    )
                },
                confirmButton = {
                    NolaActionButton(
                        onClick = { renameHostDraft.trim().takeIf { it.isNotEmpty() }?.let { viewModel.renameSavedWebHost(targetHost.id, it) }; renameTargetHostId = null },
                        enabled = renameHostDraft.trim().isNotEmpty(),
                    ) { Text(stringResource(R.string.common_save)) }
                },
                dismissButton = { TextButton(onClick = { renameTargetHostId = null }) { Text(stringResource(R.string.common_cancel)) } },
            )
        }
    }

    hostDetailSheetTab?.let { initialTab ->
        val activeHost = state.savedWebHosts.firstOrNull { it.id == state.activeWebHostId }
        val hostName = activeHost?.displayName?.takeIf { it.isNotBlank() } ?: state.webHostUrl.ifBlank { stringResource(R.string.models_web_host) }
        val profiles = state.hostModelProfiles.ifEmpty { state.hostModelNames.map { HostModelProfileDto(profileId = it, displayName = it, modelName = it) } }
        HostWorkspaceAndModelsSheet(
            directoryHostKey = state.workspaceGeneration.takeIf { state.switchingWebHostId == null },
            hostDisplayName = hostName, hostOnline = state.activeHostOnline, initialTab = initialTab,
            currentWorkspaceRoot = state.hostWorkspaceRoot, isScratchWorkspace = state.hostIsScratchWorkspace,
            listing = state.hostWorkspaceListing, loading = state.hostWorkspaceLoading, switching = false,
            error = state.hostWorkspaceError, hostModels = profiles,
            hostDefaultModelName = state.hostDefaultModelName ?: state.hostModelNames.firstOrNull(),
            activeHostModelOverride = null, onBrowse = viewModel::browseActiveHostWorkspaceDirectories,
            onSelectWorkspace = null, onSelectModel = null,
            onManageHostModels = if (isRelayLogicalOrigin(state.webHostUrl)) null else ({ hostDetailSheetTab = null; manageHostModels() }),
            onDismiss = { hostDetailSheetTab = null; viewModel.clearHostWorkspaceError() },
        )
    }

    state.editingApiConfig?.let { editing ->
        EndpointConfigSheet(
            loadPresets = viewModel::providerPresets,
            currentEndpoint = editing.endpoint, currentApiKey = editing.apiKey, currentModel = editing.model,
            currentWireProtocol = editing.wireProtocol, saving = state.savingEndpoint, error = state.endpointSaveError,
            onSave = { endpoint, key, model, protocol -> viewModel.saveApiEndpoint(endpoint, key, model, protocol) { viewModel.dismissEditApiModel() } },
            onDismiss = { if (!state.savingEndpoint) viewModel.dismissEditApiModel() },
        )
    }

    capabilityTarget?.let { target ->
        ModelExecutionCapabilitiesSheet(
            model = target, saving = savingCapabilities, error = capabilityError,
            onSave = { capabilities ->
                savingCapabilities = true; capabilityError = null
                viewModel.saveExecutionCapabilities(target, capabilities) { error ->
                    savingCapabilities = false; capabilityError = error
                    if (error == null) capabilityTargetId = null
                }
            },
            onDismiss = { if (!savingCapabilities) capabilityTargetId = null },
        )
    }

    if (state.showParameters) {
        state.parameterTarget?.let { target ->
            ModelParametersSheet(
                modelName = target.name, supportsTopK = target.source == ModelInfo.ModelSource.Local,
                supportsStreamOutput = target.source != ModelInfo.ModelSource.WebHost, parameters = state.parameters,
                reasoningEfforts = state.parameterSnapshot?.reasoningEfforts.orEmpty(), onUpdate = viewModel::updateParameters,
                saving = state.savingParameters, error = state.parameterError, draftVersion = state.parameterEditorVersion,
                onReload = viewModel::reloadParameters, dismissOnSubmit = false, onDismiss = viewModel::closeParameters,
            )
        }
    }

    state.modelTestTarget?.let { target ->
        ModelInferenceTestSheet(
            model = target, prompt = state.modelTestPrompt, output = state.modelTestOutput, running = state.modelTestRunning,
            firstTokenMs = state.modelTestFirstTokenMs, totalMs = state.modelTestTotalMs, error = state.modelTestError,
            onPromptChange = viewModel::updateModelTestPrompt, onRun = viewModel::runModelTest,
            onStop = viewModel::stopModelTest, onDismiss = viewModel::closeModelTest,
        )
    }

    NolaPage(modifier = Modifier.imePadding(), scrollKey = sourceTab) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (onBack != null) {
                IconButton(onClick = onBack, modifier = Modifier.size(48.dp)) {
                    Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.common_back), Modifier.size(19.dp))
                    }
                }
            }
            NolaPageHeader(
                title = stringResource(R.string.models_title), subtitle = stringResource(R.string.models_subtitle),
                compactTrailing = true, modifier = Modifier.weight(1f),
            ) {
                val refreshLabel = stringResource(R.string.common_refresh)
                val loadingLabel = stringResource(R.string.models_loading)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                    if (sourceTab == 2) {
                        val addHostLabel = stringResource(R.string.host_add_button)
                        NolaIconButton(addHostLabel, onClick = { openHostSheet(null, null) }, modifier = Modifier.size(48.dp).testTag("models.host.add")) {
                            Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                                Icon(Icons.Filled.QrCodeScanner, addHostLabel, Modifier.size(21.dp), tint = MaterialTheme.colorScheme.onSurface)
                            }
                        }
                    }
                    NolaIconButton(
                        label = refreshLabel, onClick = { viewModel.loadModels() }, enabled = !state.isLoading,
                        modifier = Modifier.size(48.dp).testTag("models.refresh").semantics {
                            contentDescription = refreshLabel
                            if (state.isLoading) stateDescription = loadingLabel
                        },
                    ) {
                        Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                            if (state.isLoading) {
                                CircularProgressIndicator(
                                    Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.primary,
                                    trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.28f), strokeCap = StrokeCap.Round,
                                )
                            } else {
                                Icon(Icons.Filled.Refresh, null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.onSurface)
                            }
                        }
                    }
                }
            }
        }

        val tabHaptics = rememberNolaHaptics()
        NolaListTabs {
            listOf(R.string.models_service_tab, R.string.models_local_models, R.string.models_web_host).forEachIndexed { index, title ->
                NolaListTab(stringResource(title), sourceTab == index, onSelect = {
                    if (sourceTab != index) { tabHaptics.selection(); viewModel.clearConnectionStatus(); sourceTab = index }
                })
            }
        }
        AnimatedVisibility(visible = state.connectionTestResult?.isNotEmpty() == true, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            state.connectionTestResult?.takeIf { it.isNotEmpty() }?.let { result ->
                val success = state.connectionTestSucceeded != false
                val statusTint = if (success) NolaColors.success else MaterialTheme.colorScheme.error
                Row(
                    modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }
                        .clip(RoundedCornerShape(NolaRadius.lg)).background(statusTint.copy(alpha = 0.08f))
                        .padding(horizontal = NolaSpacing.md, vertical = NolaSpacing.sm),
                    horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(if (success) Icons.Filled.Check else Icons.Filled.ErrorOutline, null, tint = statusTint, modifier = Modifier.size(18.dp))
                    Text(result, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                    IconButton(onClick = viewModel::clearConnectionStatus, modifier = Modifier.size(48.dp)) {
                        Icon(Icons.Filled.Close, stringResource(R.string.common_close), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(17.dp))
                    }
                }
            }
        }

        AnimatedContent(
            targetState = sourceTab,
            transitionSpec = { fadeIn(nolaTween(NolaMotion.controlState)) togetherWith fadeOut(nolaTween(NolaMotion.fast)) },
            label = "models-source-tab-body",
        ) { activeTab ->
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.xl)) {
                when (activeTab) {
                    0 -> {
                        LaunchedEffect(Unit) { viewModel.loadChatGptPlanStatus() }
                        ChatGptAccountCard(
                            status = state.chatGptPlan, busy = state.chatGptPlanBusy, error = state.chatGptPlanError,
                            selectedModelId = state.selectedModelId, onSignIn = { viewModel.startChatGptSignIn(openExternalUrl) },
                            onReopenUrl = openExternalUrl, onCancel = viewModel::cancelChatGptSignIn,
                            onRefresh = viewModel::refreshChatGptModels, onSignOut = viewModel::disconnectChatGptAccount,
                            onSelectModel = viewModel::selectChatGptModel,
                        )
                        if (state.officialModels.isNotEmpty()) {
                            renderModelListCard(stringResource(R.string.models_api_models), state.officialModels)
                        }
                        if (state.configuredApiModels.isNotEmpty()) {
                            renderModelListCard(
                                title = stringResource(R.string.models_configured_endpoint_models), models = state.configuredApiModels,
                                onEdit = viewModel::openEditApiModel, onDeleteLocal = { modelToDeleteId = it.selectionId },
                                onCapabilities = { capabilityError = null; capabilityTargetId = it.selectionId },
                            )
                        }
                        val hasConfiguredApiModels = state.officialModels.isNotEmpty() || state.configuredApiModels.isNotEmpty()
                        var showAddApiForm by rememberSaveable(hasConfiguredApiModels) { mutableStateOf(!hasConfiguredApiModels) }
                        val addApiForm: @Composable () -> Unit = {
                            EndpointConfigFields(
                                loadPresets = viewModel::providerPresets,
                                initialEndpoint = "", initialApiKey = "", initialModel = "",
                                initialWireProtocol = ModelWireProtocol.ChatCompletions,
                                saving = state.savingEndpoint || state.activatingModelId != null,
                                error = if (state.editingApiConfig == null) state.endpointSaveError else null, draft = viewModel.connectionDraft,
                                onSave = { endpoint, key, model, protocol -> viewModel.saveApiEndpoint(endpoint, key, model, protocol) { showAddApiForm = false } },
                            )
                        }
                        NolaCard {
                            if (hasConfiguredApiModels) {
                                NolaDisclosureBar(
                                    title = stringResource(R.string.models_add_api_model), expanded = showAddApiForm,
                                    onToggle = { showAddApiForm = !showAddApiForm }, modifier = Modifier.testTag(MODEL_API_CONNECTION_TEST_TAG),
                                )
                                AnimatedVisibility(visible = showAddApiForm, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) { addApiForm() }
                            } else {
                                NolaSectionTitle(icon = Icons.Filled.Add, title = stringResource(R.string.models_add_api_model))
                                addApiForm()
                            }
                        }
                        ModelConnectionsSection(
                            state, viewModel::loadConnectionInventory,
                            connectHost = { sourceTab = 2; showWebHostSheet = true }, manageHost = manageHostModels,
                        )
                    }
                    1 -> {
                        var cleanup by remember { mutableStateOf<DeviceModelStore.UnlistedFile?>(null) }
                        state.unlistedFiles.forEach { file ->
                            TextButton(onClick = { cleanup = file }) {
                                Text(stringResource(R.string.model_unlisted_file, file.name, Formatter.formatFileSize(context, file.size)))
                            }
                        }
                        cleanup?.let { file ->
                            NolaAlertDialog(
                                onDismissRequest = { cleanup = null },
                                title = { Text(stringResource(R.string.common_delete)) },
                                text = { Text(stringResource(R.string.model_unlisted_file, file.name, Formatter.formatFileSize(context, file.size))) },
                                confirmButton = { TextButton(onClick = { cleanup = null; viewModel.deleteUnlisted(file) }) { Text(stringResource(R.string.common_delete)) } },
                                dismissButton = { TextButton(onClick = { cleanup = null }) { Text(stringResource(R.string.common_cancel)) } },
                            )
                        }
                        if (state.installedLocalModels.isNotEmpty()) {
                            renderModelListCard(
                                title = stringResource(R.string.models_local_models), models = state.installedLocalModels,
                                runningLocalModelId = state.runningLocalModelId,
                                onStartLocal = { model -> if (state.runningLocalModelId == model.id) viewModel.stopLocalModel() else viewModel.startLocalModel(model) },
                                onDeleteLocal = { modelToDeleteId = it.selectionId },
                            )
                        }
                        LocalModelsDownloadCard(state = state, viewModel = viewModel)
                    }
                    2 -> {
                        if (state.webHostModel == null) ModelActionTile(
                            title = stringResource(R.string.chat_setup_host), modifier = Modifier.testTag(MODEL_HOST_CONNECTION_TEST_TAG),
                            subtitle = stringResource(R.string.chat_setup_host_body), icon = Icons.Filled.QrCodeScanner,
                            tint = MaterialTheme.colorScheme.primary, onClick = { openHostSheet(null, null) },
                        )
                        LanHostDiscoverySection(
                            searching = state.lanDiscoverySearching, discoveredHosts = state.discoveredLanHosts,
                            onToggleScan = viewModel::toggleLanDiscovery,
                            onPairDiscovered = { host -> viewModel.stopLanDiscovery(); openHostSheet(host.origin, host.hostId) },
                        )
                        val activeSavedHost = state.savedWebHosts.firstOrNull { it.id == state.activeWebHostId }
                        val activeHostName = activeSavedHost?.displayName?.takeIf { it.isNotBlank() } ?: state.webHostUrl.ifBlank { stringResource(R.string.models_web_host) }
                        val transportTag = state.activeHostTransportTag
                            ?: state.verifiedHostTransport?.let { if (it == VerifiedHostTransport.Tailcat) "Tailcat" else "LAN" }

                        state.webHostModel?.let { webHostModel ->
                            HostSectionHeading(R.string.host_section_current_connection, topPadding = 4.dp)
                            ActiveHostOverviewCard(
                                hostName = activeHostName, online = state.activeHostOnline, transportTag = transportTag, latencyMs = state.activeHostLatencyMs,
                                workspaceRoot = state.hostWorkspaceRoot, isScratchWorkspace = state.hostIsScratchWorkspace,
                                defaultModelName = state.hostDefaultModelName ?: state.hostModelNames.firstOrNull(),
                                modelCount = state.hostModelNames.size, isSelected = state.selectedModelSource == ModelInfo.ModelSource.WebHost,
                                activating = state.activatingModelSource == ModelInfo.ModelSource.WebHost,
                                onActivate = { viewModel.selectModel(webHostModel) },
                                onOpenWorkspacePicker = { hostDetailSheetTab = 0 }, onOpenModelsSheet = { hostDetailSheetTab = 1 },
                                onEditConnection = { openHostSheet(state.webHostUrl, null) },
                            )
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                if (isRelayLogicalOrigin(state.webHostUrl)) {
                                    Text(
                                        stringResource(R.string.models_host_relay_manage),
                                        modifier = Modifier.weight(1f).align(Alignment.CenterVertically),
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                } else {
                                    TextButton(enabled = !state.openingHostManagement, onClick = manageHostModels, modifier = Modifier.weight(1f).testTag("models.web_host.manage")) {
                                        Text(stringResource(R.string.model_connections_host_manage), maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                                TextButton(onClick = { confirmDisconnectAddress = state.webHostUrl }, modifier = Modifier.testTag("models.web_host.disconnect")) {
                                    Text(stringResource(R.string.models_web_host_disconnect), color = MaterialTheme.colorScheme.error)
                                }
                            }
                        }

                        val inactiveHosts = state.savedWebHosts.filter { it.id != state.activeWebHostId }
                        if (inactiveHosts.isNotEmpty()) {
                            HostSectionHeading(R.string.host_section_connected_history, topPadding = 6.dp)
                            SavedWebHostsCard(
                                hosts = inactiveHosts, reachability = state.hostReachability, switchingHostId = state.switchingWebHostId,
                                onSwitch = viewModel::switchWebHost,
                                onRename = { host -> renameTargetHostId = host.id; renameHostDraft = host.displayName },
                                onRemove = viewModel::removeSavedWebHost,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun HostSectionHeading(@StringRes resId: Int, topPadding: Dp) {
    Text(
        text = stringResource(resId), style = MaterialTheme.typography.labelLarge,
        fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(top = topPadding),
    )
}

@Composable
private fun LocalModelsDownloadCard(state: ModelsUiState, viewModel: ModelsViewModel) {
    val context = LocalContext.current
    val tabHaptics = rememberNolaHaptics()
    val isDark = NolaColors.isDark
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
        if (q.isEmpty()) { remoteLocalEntries = emptyList(); localSearchError = null; localSearching = false; return }
        if (isDirectGgufUrlQuery(q)) {
            val fileName = q.substringAfterLast('/').substringBefore('?').ifBlank { "custom.gguf" }
            val cleanId = fileName.removeSuffix(".gguf").lowercase().replace(Regex("[^a-z0-9._-]+"), "-")
            remoteLocalEntries = listOf(DeviceModelCatalogEntry(
                id = "custom-$cleanId", displayName = fileName.removeSuffix(".gguf"), publisher = customUrlPublisher,
                quantization = "GGUF", downloadUrl = q, modelScopeUrl = q, sha256 = "", byteSize = 0L,
                contextWindow = 32_768, recommendedRamBytes = 4L * 1024 * 1024 * 1024, recommended = false,
            ))
            localSearchError = null; localSearching = false; return
        }
        localSearching = true; localSearchError = null
        localSearchJob = localSearchScope.launch {
            val currentJob = coroutineContext[Job]
            try {
                val found = withContext(Dispatchers.IO) { searchRemoteGgufModels(q, source) }
                remoteLocalEntries = found
                if (found.isEmpty()) localSearchError = localSearchEmptyMsg
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                localSearchError = e.message?.takeIf { it.isNotBlank() } ?: localSearchEmptyMsg
            } finally {
                if (localSearchJob === currentJob) localSearching = false
            }
        }
    }

    NolaCard {
        NolaSectionTitle(icon = Icons.Filled.Download, title = stringResource(R.string.models_download_models))
        Row(
            Modifier.fillMaxWidth().selectableGroup().background(NolaColors.segmentTrack, CircleShape)
                .then(if (isDark) Modifier.border(0.75.dp, NolaColors.hairlineBorder, CircleShape) else Modifier).padding(3.dp),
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
                                if (localSearchQuery.isNotBlank()) triggerLocalSearch(source)
                            }
                        }).padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(source.label, style = MaterialTheme.typography.labelMedium,
                        color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                }
            }
        }
        OutlinedTextField(
            value = localSearchQuery,
            onValueChange = {
                localSearchQuery = it
                if (it.isBlank()) { localSearchJob?.cancel(); remoteLocalEntries = emptyList(); localSearchError = null; localSearching = false }
            },
            placeholder = { Text(stringResource(R.string.models_local_search_hint), maxLines = 1, overflow = TextOverflow.Ellipsis) },
            singleLine = true, shape = CircleShape,
            leadingIcon = { Icon(Icons.Filled.Search, null, Modifier.size(18.dp)) },
            trailingIcon = {
                if (localSearching) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                else if (localSearchQuery.isNotBlank()) {
                    val isDirect = isDirectGgufUrlQuery(localSearchQuery)
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconButton(onClick = { triggerLocalSearch() }) {
                            Icon(if (isDirect) Icons.Filled.Download else Icons.Filled.Search,
                                stringResource(if (isDirect) R.string.models_local_import_url else R.string.common_search), Modifier.size(18.dp))
                        }
                        IconButton(onClick = { localSearchQuery = ""; remoteLocalEntries = emptyList(); localSearchError = null }) {
                            Icon(Icons.Filled.Close, stringResource(R.string.common_close), Modifier.size(18.dp))
                        }
                    }
                }
            },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { triggerLocalSearch() }),
            modifier = Modifier.fillMaxWidth().testTag("models.local.search"),
        )
        localSearchError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        (remoteLocalEntries.ifEmpty { state.deviceCatalog }).forEach { entry ->
            val isDownloading = state.downloadingModelId == entry.id
            DeviceModelCatalogRow(
                entry = entry, deviceRamBytes = deviceRamBytes, installed = state.installedLocalModels.any { it.id == entry.id },
                downloading = isDownloading, progress = if (isDownloading) state.downloadProgress else null,
                downloadedBytes = if (isDownloading) state.downloadedBytes else 0L,
                totalBytes = if (isDownloading) state.totalBytes else null,
                downloadsBlocked = state.downloadingModelId != null,
                onDownload = { viewModel.downloadLocalModel(entry) }, onCancelDownload = viewModel::cancelLocalModelDownload,
            )
        }
    }
}

@Composable
private fun LanHostDiscoverySection(
    searching: Boolean, discoveredHosts: List<DiscoveredLanHost>,
    onToggleScan: () -> Unit, onPairDiscovered: (DiscoveredLanHost) -> Unit,
) {
    val isDark = NolaColors.isDark
    val accentBlue = HostAccentBlue
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Surface(
            onClick = onToggleScan, shape = RoundedCornerShape(999.dp),
            color = accentBlue.copy(alpha = if (isDark) 0.14f else 0.08f),
            border = BorderStroke(1.dp, accentBlue.copy(alpha = if (isDark) 0.35f else 0.28f)),
            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp).testTag("models.host.lan_discovery"),
        ) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.Center) {
                if (searching) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = accentBlue)
                else Icon(painterResource(R.drawable.nola_host), null, tint = accentBlue, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(if (searching) R.string.host_lan_discovering else R.string.host_lan_discover_button),
                    style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium, color = accentBlue)
            }
        }
        if (discoveredHosts.isNotEmpty()) {
            Surface(
                shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow,
                border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth().testTag("models.host.lan_results"),
            ) {
                Column(Modifier.padding(vertical = 4.dp)) {
                    discoveredHosts.forEachIndexed { idx, host ->
                        Row(
                            modifier = Modifier.fillMaxWidth().clickable { onPairDiscovered(host) }
                                .padding(horizontal = 14.dp, vertical = 10.dp).testTag("models.host.lan_item.${host.id}"),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(painterResource(R.drawable.nola_host), null, tint = accentBlue, modifier = Modifier.size(18.dp))
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(host.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(host.origin, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            OutlinedButton(onClick = { onPairDiscovered(host) }, modifier = Modifier.heightIn(min = 34.dp), contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)) {
                                Text(stringResource(R.string.host_lan_pair_action), style = MaterialTheme.typography.labelMedium)
                            }
                        }
                        if (idx != discoveredHosts.lastIndex) HorizontalDivider(color = NolaColors.hairlineBorder)
                    }
                }
            }
        }
    }
}

@Composable
private fun ActiveHostOverviewCard(
    hostName: String, online: Boolean, transportTag: String?, latencyMs: Int?, workspaceRoot: String?,
    isScratchWorkspace: Boolean, defaultModelName: String?, modelCount: Int, isSelected: Boolean, activating: Boolean,
    onActivate: () -> Unit, onOpenWorkspacePicker: () -> Unit, onOpenModelsSheet: () -> Unit, onEditConnection: () -> Unit,
) {
    val isDark = NolaColors.isDark
    val accentBlue = HostAccentBlue
    val statusLine = listOfNotNull(
        stringResource(if (online) R.string.host_status_online else R.string.host_status_offline),
        transportTag?.takeIf { it.isNotBlank() },
        latencyMs?.takeIf { online }?.let { stringResource(R.string.host_latency_ms_format, it) },
    ).joinToString(" · ")
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = accentBlue.copy(alpha = if (isDark) 0.14f else 0.08f),
        border = BorderStroke(1.dp, accentBlue.copy(alpha = if (isDark) 0.55f else 0.45f)),
        modifier = Modifier.fillMaxWidth().testTag("models.host.overview"),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(hostName, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    HostStatusSubtitleRow(online, statusLine, dotSize = 8.dp, style = MaterialTheme.typography.labelMedium)
                }
                if (!isSelected) {
                    OutlinedButton(onClick = onActivate, enabled = !activating, modifier = Modifier.heightIn(min = 34.dp), contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)) {
                        if (activating) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                        else Text(stringResource(R.string.host_use_active_button), style = MaterialTheme.typography.labelMedium)
                    }
                } else {
                    NolaBadge(text = stringResource(R.string.host_roster_active_badge), icon = Icons.Filled.Check, tint = accentBlue)
                }
                IconButton(onClick = onEditConnection, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag(MODEL_HOST_CONNECTION_TEST_TAG)) {
                    Icon(Icons.Filled.Settings, stringResource(R.string.models_web_host), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                }
            }
            HorizontalDivider(color = accentBlue.copy(alpha = 0.22f))
            HostOverviewActionRow(
                iconRes = R.drawable.nola_folder, label = stringResource(R.string.host_overview_workspace),
                badgeText = if (isScratchWorkspace) stringResource(R.string.host_workspace_sandbox_badge) else null,
                value = com.nola.ui.components.hostWorkspaceCompactPath(
                    workspaceRoot, stringResource(R.string.host_workspace_pill_default),
                ),
                actionLabel = "${stringResource(R.string.host_models_view_action)} ›", accentColor = accentBlue,
                testTag = "models.host.overview.workspace", onClick = onOpenWorkspacePicker,
            )
            HostOverviewActionRow(
                iconRes = R.drawable.nola_models, label = stringResource(R.string.host_overview_models),
                value = when {
                    defaultModelName != null && modelCount > 1 -> stringResource(R.string.host_models_summary_format, defaultModelName, modelCount)
                    defaultModelName != null -> defaultModelName
                    else -> stringResource(R.string.host_overview_no_models)
                },
                actionLabel = "${stringResource(R.string.host_models_view_action)} ›", accentColor = accentBlue,
                testTag = "models.host.overview.models", onClick = onOpenModelsSheet,
            )
        }
    }
}

@Composable
private fun HostOverviewActionRow(
    @DrawableRes iconRes: Int, label: String, value: String, actionLabel: String,
    accentColor: Color, testTag: String, badgeText: String? = null, onClick: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(onClick = onClick).padding(vertical = 4.dp).testTag(testTag),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(painterResource(iconRes), null, modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (badgeText != null) NolaBadge(text = badgeText, tint = MaterialTheme.colorScheme.tertiary)
            }
            Text(value, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text(actionLabel, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium, color = accentColor)
    }
}

@Composable
private fun formatRelativeHostTime(lastConnectedAtMs: Long): String {
    if (lastConnectedAtMs <= 0L) return ""
    val diffMs = (System.currentTimeMillis() - lastConnectedAtMs).coerceAtLeast(0L)
    val minutes = diffMs / 60_000L; val hours = diffMs / 3_600_000L; val days = diffMs / 86_400_000L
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
    hosts: List<SavedWebHostProfile>, reachability: Map<String, HostProbeStatus>, switchingHostId: String?,
    onSwitch: (String) -> Unit, onRename: (SavedWebHostProfile) -> Unit, onRemove: (String) -> Unit,
) {
    val accentBlue = HostAccentBlue
    Column(Modifier.fillMaxWidth().testTag("models.host.roster"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        hosts.forEach { host ->
            val probe = reachability[host.id]
            val isOnline = probe?.online == true
            val isSwitching = host.id == switchingHostId
            val statusSubtitle = if (isOnline) {
                listOfNotNull(
                    stringResource(R.string.host_status_online),
                    (probe?.transportTag ?: host.lastTransportTag)?.takeIf { it.isNotBlank() },
                    probe?.latencyMs?.let { stringResource(R.string.host_latency_ms_format, it) },
                ).joinToString(" · ")
            } else {
                listOfNotNull(stringResource(R.string.host_status_offline), formatRelativeHostTime(host.lastConnectedAtMs).takeIf { it.isNotBlank() }).joinToString(" · ")
            }
            Surface(
                shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainerLow,
                border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.fillMaxWidth().testTag("models.host.roster.item.${host.id}"),
            ) {
                Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Icon(painterResource(R.drawable.nola_host), null,
                            tint = if (isOnline) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            Text(host.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            HostStatusSubtitleRow(isOnline, statusSubtitle, dotSize = 7.dp, style = MaterialTheme.typography.labelSmall)
                        }
                        Surface(
                            onClick = { if (switchingHostId == null) onSwitch(host.id) }, shape = RoundedCornerShape(999.dp),
                            color = if (isOnline) accentBlue.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceContainerHigh,
                            border = BorderStroke(1.dp, if (isOnline) accentBlue.copy(alpha = 0.45f) else NolaColors.hairlineBorder),
                            modifier = Modifier.heightIn(min = 34.dp),
                        ) {
                            Box(Modifier.padding(horizontal = 14.dp, vertical = 6.dp), contentAlignment = Alignment.Center) {
                                if (isSwitching) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                                else Text(stringResource(if (isOnline) R.string.host_roster_switch else R.string.host_roster_reconnect),
                                    style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium,
                                    color = if (isOnline) accentBlue else MaterialTheme.colorScheme.onSurface)
                            }
                        }
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(painterResource(R.drawable.nola_folder), null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp))
                        Text(
                            host.lastWorkspaceRoot?.takeIf { it.isNotBlank() }?.let { hostWorkspaceCompactPath(it, it) } ?: host.address,
                            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = { onRename(host) }, enabled = switchingHostId == null, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                            colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant),
                        ) { Icon(painterResource(R.drawable.nola_edit), stringResource(R.string.host_roster_rename_title), Modifier.size(15.dp)) }
                        Spacer(Modifier.width(4.dp))
                        IconButton(
                            onClick = { onRemove(host.id) }, enabled = switchingHostId == null, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                            colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.error),
                        ) { Icon(Icons.Filled.Delete, stringResource(R.string.host_roster_remove), Modifier.size(16.dp)) }
                    }
                }
            }
        }
    }
}

@Composable
fun ModelListCard(
    title: String, models: List<ModelInfo>, selectedModelId: String?, selectedModelSource: ModelInfo.ModelSource?,
    activatingModelId: String?, activatingModelSource: ModelInfo.ModelSource?, runningLocalModelId: String? = null,
    onSelect: (ModelInfo) -> Unit, onStartLocal: ((ModelInfo) -> Unit)? = null, onEdit: ((ModelInfo) -> Unit)? = null,
    onDeleteLocal: ((ModelInfo) -> Unit)? = null, onTest: ((ModelInfo) -> Unit)? = null,
    onCapabilities: ((ModelInfo) -> Unit)? = null, onParams: (ModelInfo) -> Unit,
) {
    NolaCard {
        NolaSectionTitle(icon = Icons.AutoMirrored.Filled.List, title = title)
        val anyActivating = activatingModelId != null
        models.forEachIndexed { index, model ->
            key(model.source, model.selectionId) {
                ModelRow(
                    model = model,
                    isSelected = model.selectionId == selectedModelId && model.source == selectedModelSource,
                    isActivating = model.selectionId == activatingModelId && model.source == activatingModelSource,
                    isAnyActivating = anyActivating, isRunning = model.id == runningLocalModelId,
                    onClick = { onSelect(model) }, onStartLocal = onStartLocal?.let { action -> { action(model) } },
                    onEdit = onEdit?.takeUnless { model.managedConnection }?.let { action -> { action(model) } }, onDeleteLocal = onDeleteLocal?.let { action -> { action(model) } },
                    onTest = onTest?.let { action -> { action(model) } }, onCapabilities = onCapabilities?.let { action -> { action(model) } },
                    onParams = { onParams(model) },
                )
            }
            if (index != models.lastIndex) HorizontalDivider(color = NolaColors.hairlineBorder)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GuardedEditorSheet(
    busy: Boolean, dirty: Boolean, onDismiss: () -> Unit,
    content: @Composable (requestDismiss: () -> Unit) -> Unit,
) {
    var showDiscardDialog by rememberSaveable { mutableStateOf(false) }
    val requestDismiss = { if (!busy) { if (dirty) showDiscardDialog = true else onDismiss() } }
    NolaModalBottomSheet(
        onDismissRequest = requestDismiss,
        sheetState = rememberGuardedEditorSheetState(busy, dirty) { showDiscardDialog = true },
    ) { content(requestDismiss) }
    if (showDiscardDialog) DiscardChangesDialog(onDiscard = onDismiss, onKeepEditing = { showDiscardDialog = false })
}

@Composable
private fun ModelExecutionCapabilitiesSheet(
    model: ModelInfo, saving: Boolean, error: String?,
    onSave: (ModelExecutionCapabilities) -> Unit, onDismiss: () -> Unit,
) {
    val initial = model.executionCapabilities
    var toolCalls by remember(model.profileId) { mutableStateOf(initial.toolCalls) }
    var imageInput by remember(model.profileId) { mutableStateOf(initial.imageInput) }
    var reasoning by remember(model.profileId) { mutableStateOf(initial.reasoning) }
    var samplingParameters by remember(model.profileId) { mutableStateOf(initial.samplingParameters) }
    var outputField by remember(model.profileId) { mutableStateOf(initial.chatOutputTokenField) }
    val dirty = toolCalls != initial.toolCalls || imageInput != initial.imageInput ||
        reasoning != initial.reasoning || samplingParameters != initial.samplingParameters || outputField != initial.chatOutputTokenField

    GuardedEditorSheet(busy = saving, dirty = dirty, onDismiss = onDismiss) { requestDismiss ->
        Column(
            modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(horizontal = 24.dp, vertical = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.models_execution_capabilities), style = MaterialTheme.typography.titleLarge)
            Text(model.name, style = MaterialTheme.typography.bodyMedium)
            Text(stringResource(R.string.models_execution_capabilities_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            listOf(
                Triple(R.string.models_execution_tools, toolCalls, { v: Boolean -> toolCalls = v }),
                Triple(R.string.models_execution_images, imageInput, { v: Boolean -> imageInput = v }),
                Triple(R.string.thinking_process, reasoning, { v: Boolean -> reasoning = v }),
                Triple(R.string.models_execution_sampling, samplingParameters, { v: Boolean -> samplingParameters = v }),
            ).forEach { (label, checked, update) ->
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).toggleable(checked, enabled = !saving, role = Role.Switch, onValueChange = update).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(label), modifier = Modifier.weight(1f))
                    NolaSwitch(checked = checked, onCheckedChange = null, enabled = !saving)
                }
            }
            Text(stringResource(R.string.models_execution_output_field), style = MaterialTheme.typography.titleSmall)
            listOf(
                ChatOutputTokenField.Auto to R.string.models_execution_output_auto,
                ChatOutputTokenField.MaxTokens to R.string.models_execution_output_standard,
                ChatOutputTokenField.MaxCompletionTokens to R.string.models_execution_output_completion,
            ).forEach { (value, labelRes) ->
                NolaRadioOption(label = stringResource(labelRes), selected = outputField == value, enabled = !saving) { outputField = value }
            }
            if (error != null) Text(error, color = MaterialTheme.colorScheme.error)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = requestDismiss, enabled = !saving) { Text(stringResource(R.string.common_cancel)) }
                NolaActionButton(
                    onClick = { onSave(initial.copy(toolCalls = toolCalls, imageInput = imageInput, reasoning = reasoning, samplingParameters = samplingParameters, chatOutputTokenField = outputField)) },
                    enabled = (dirty || !model.executionCapabilitiesDeclared) && !saving, modifier = Modifier.heightIn(min = 44.dp),
                ) { Text(stringResource(R.string.common_save)) }
            }
        }
    }
}

@Composable
private fun DeviceModelCatalogRow(
    entry: DeviceModelCatalogEntry, deviceRamBytes: Long, installed: Boolean, downloading: Boolean,
    progress: Float?, downloadedBytes: Long = 0L, totalBytes: Long? = null,
    downloadsBlocked: Boolean, onDownload: () -> Unit, onCancelDownload: () -> Unit,
) {
    val context = LocalContext.current
    val (fitLabel, fitTint) = when (entry.fitForRam(deviceRamBytes)) {
        DeviceModelFit.Best -> stringResource(R.string.models_device_fit_best) to MaterialTheme.colorScheme.primary
        DeviceModelFit.Light -> stringResource(R.string.models_device_fit_light) to NolaColors.success
        DeviceModelFit.Large -> stringResource(R.string.models_device_fit_large) to MaterialTheme.colorScheme.onSurfaceVariant
    }
    Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(entry.displayName, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                NolaBadge(text = fitLabel, tint = fitTint)
            }
            Text("${DeviceModelCatalog.formatGb(entry.byteSize)} · ${entry.quantization} · ${entry.contextWindow / 1024}K",
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (downloading) {
                if (progress != null) {
                    LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
                } else {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
                val progressParts = buildList {
                    if (progress != null) add("${(progress * 100f).toInt().coerceIn(0, 100)}%")
                    val resolvedTotal = totalBytes?.takeIf { it > 0L }
                    when {
                        resolvedTotal != null -> add("${Formatter.formatFileSize(context, downloadedBytes)} / ${Formatter.formatFileSize(context, resolvedTotal)}")
                        downloadedBytes > 0L -> add(Formatter.formatFileSize(context, downloadedBytes))
                    }
                }
                if (progressParts.isNotEmpty()) {
                    Text(
                        progressParts.joinToString(" · "),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        when {
            installed -> NolaBadge(stringResource(R.string.models_installed), icon = Icons.Filled.Check)
            downloading -> TextButton(onClick = onCancelDownload) { Text(stringResource(R.string.common_cancel)) }
            else -> TextButton(onClick = onDownload, enabled = !downloadsBlocked) { Text(stringResource(R.string.models_download)) }
        }
    }
}

@Composable
fun ModelRow(
    model: ModelInfo, isSelected: Boolean, isActivating: Boolean, isAnyActivating: Boolean = isActivating, isRunning: Boolean = false,
    onClick: () -> Unit, onStartLocal: (() -> Unit)? = null, onEdit: (() -> Unit)? = null,
    onDeleteLocal: (() -> Unit)? = null, onTest: (() -> Unit)? = null, onCapabilities: (() -> Unit)? = null, onParams: () -> Unit,
) {
    val (sourceIcon, sourceTint, detailRes) = when (model.source) {
        ModelInfo.ModelSource.Cloud -> Triple(Icons.Filled.Cloud, MaterialTheme.colorScheme.primary, R.string.models_cloud_detail)
        ModelInfo.ModelSource.Local -> Triple(Icons.Filled.Tune, MaterialTheme.colorScheme.tertiary, R.string.models_local_detail)
        ModelInfo.ModelSource.WebHost -> Triple(Icons.Filled.Security, NolaColors.success, R.string.models_web_host_detail)
    }
    val rowBackground by animateColorAsState(if (isSelected) MaterialTheme.colorScheme.primary.copy(alpha = 0.07f) else Color.Transparent, nolaTween(NolaMotion.base), label = "model-row-selection")
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val compact = maxWidth < 380.dp
        val renderActions: @Composable (Boolean) -> Unit = { includeOverflow ->
            ModelRowActions(model, isSelected, isActivating, isAnyActivating, isRunning, includeOverflow, onClick, onStartLocal, onEdit, onDeleteLocal, onTest, onCapabilities, onParams)
        }
        Column(
            modifier = Modifier.fillMaxWidth().testTag(MODEL_ROW_TEST_TAG_PREFIX + model.selectionId).heightIn(min = 58.dp)
                .clip(RoundedCornerShape(10.dp)).background(rowBackground).clickable(enabled = !isAnyActivating, onClick = onClick)
                .padding(horizontal = 10.dp, vertical = 9.dp),
            verticalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 0.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(36.dp).clip(RoundedCornerShape(NolaRadius.md)).background(sourceTint.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                    Icon(sourceIcon, null, tint = sourceTint, modifier = Modifier.size(18.dp))
                }
                Spacer(Modifier.size(NolaSpacing.sm))
                Column(Modifier.weight(1f).padding(2.dp).testTag(MODEL_ROW_COPY_TEST_TAG_PREFIX + model.selectionId)) {
                    Text(model.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    val route = model.endpointHost?.let { host ->
                        model.endpointProtocol?.let { "$host · " + wireProtocolLabel(it) } ?: host
                    }
                    Text(route ?: stringResource(detailRes), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                if (!compact) { Spacer(Modifier.size(NolaSpacing.sm)); renderActions(true) }
                else if (model.source != ModelInfo.ModelSource.WebHost) ModelRowOverflowButton(model, isAnyActivating, isRunning, onEdit, onDeleteLocal, onTest, onCapabilities, onParams)
            }
            if (compact) {
                Row(Modifier.fillMaxWidth().padding(start = 46.dp), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) { renderActions(false) }
            }
        }
    }
}

@Composable
private fun ModelRowActions(
    model: ModelInfo, isSelected: Boolean, isActivating: Boolean, isAnyActivating: Boolean, isRunning: Boolean, includeOverflow: Boolean,
    onClick: () -> Unit, onStartLocal: (() -> Unit)?, onEdit: (() -> Unit)?,
    onDeleteLocal: (() -> Unit)?, onTest: (() -> Unit)?, onCapabilities: (() -> Unit)?, onParams: () -> Unit,
) {
    val haptics = rememberNolaHaptics()
    Row(Modifier.testTag(MODEL_ROW_ACTIONS_TEST_TAG_PREFIX + model.selectionId), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        AnimatedContent(
            targetState = when { isActivating -> 0; isSelected -> 1; else -> 2 },
            transitionSpec = { fadeIn(nolaTween(NolaMotion.base)) togetherWith fadeOut(nolaTween(NolaMotion.fast)) },
            contentAlignment = Alignment.CenterStart, label = "model-row-action",
        ) { state ->
            when (state) {
                0 -> Row(verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(15.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.primary)
                    Spacer(Modifier.size(6.dp))
                    Text(stringResource(R.string.models_activating), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                }
                1 -> NolaBadge(stringResource(R.string.models_selected), icon = Icons.Filled.Check, tint = NolaColors.success)
                else -> TextButton(onClick = onClick, enabled = !isAnyActivating) {
                    Icon(Icons.Filled.Check, null, Modifier.size(16.dp)); Spacer(Modifier.size(4.dp)); Text(stringResource(R.string.models_use))
                }
            }
        }
        if (model.source == ModelInfo.ModelSource.Local && onStartLocal != null) {
            TextButton(onClick = { if (isRunning) haptics.warning() else haptics.primaryAction(); onStartLocal() }, enabled = !isAnyActivating) {
                Text(stringResource(if (isRunning) R.string.models_stop else R.string.models_start))
            }
        }
        if (includeOverflow && model.source != ModelInfo.ModelSource.WebHost) {
            ModelRowOverflowButton(model, isAnyActivating, isRunning, onEdit, onDeleteLocal, onTest, onCapabilities, onParams)
        }
    }
}

@Composable
private fun ModelRowOverflowButton(
    model: ModelInfo, isAnyActivating: Boolean, isRunning: Boolean,
    onEdit: (() -> Unit)?, onDeleteLocal: (() -> Unit)?, onTest: (() -> Unit)?, onCapabilities: (() -> Unit)?, onParams: () -> Unit,
) {
    val haptics = rememberNolaHaptics()
    var overflowExpanded by remember(model.selectionId) { mutableStateOf(false) }
    Box {
        IconButton(
            onClick = { overflowExpanded = true }, enabled = !isAnyActivating,
            modifier = Modifier.size(48.dp).testTag("models.row.menu." + model.selectionId),
            colors = IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant),
        ) { Icon(Icons.Filled.MoreVert, stringResource(R.string.intelligence_more)) }
        DropdownMenu(expanded = overflowExpanded, onDismissRequest = { overflowExpanded = false }) {
            @Composable
            fun menuItem(labelRes: Int, enabled: Boolean = true, destructive: Boolean = false, icon: @Composable () -> Unit, onClick: () -> Unit) {
                val color = if (!destructive) Color.Unspecified else MaterialTheme.colorScheme.error.copy(alpha = if (enabled) 1f else 0.38f)
                DropdownMenuItem(text = { Text(stringResource(labelRes), color = color) }, leadingIcon = icon, enabled = enabled, onClick = { overflowExpanded = false; onClick() })
            }
            if (onEdit != null) menuItem(R.string.intelligence_edit, icon = { Icon(Icons.Filled.Edit, null, Modifier.size(18.dp)) }, onClick = onEdit)
            menuItem(R.string.common_parameters, icon = { Icon(painterResource(R.drawable.nola_settings), null, Modifier.size(18.dp)) }, onClick = onParams)
            if (onTest != null) menuItem(R.string.models_inference_test, icon = { Icon(painterResource(R.drawable.nola_execution), null, Modifier.size(18.dp)) }, onClick = onTest)
            if (onCapabilities != null) menuItem(R.string.models_execution_capabilities, icon = { Icon(Icons.Filled.Security, null, Modifier.size(18.dp)) }, onClick = onCapabilities)
            if (onDeleteLocal != null) {
                val tint = MaterialTheme.colorScheme.error.copy(alpha = if (!isRunning) 1f else 0.38f)
                menuItem(R.string.common_delete, enabled = !isRunning, destructive = true,
                    icon = { Icon(Icons.Filled.Delete, null, tint = tint, modifier = Modifier.size(18.dp)) }, onClick = { haptics.warning(); onDeleteLocal() })
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ModelInferenceTestSheet(
    model: ModelInfo, prompt: String, output: String, running: Boolean,
    firstTokenMs: Long?, totalMs: Long?, error: String?,
    onPromptChange: (String) -> Unit, onRun: () -> Unit, onStop: () -> Unit, onDismiss: () -> Unit,
) {
    NolaModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier.fillMaxWidth().imePadding().navigationBarsPadding().verticalScroll(rememberScrollState())
                .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.md),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Text(stringResource(R.string.models_inference_test), style = MaterialTheme.typography.titleLarge)
            Text(model.name, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(stringResource(R.string.models_inference_test_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            OutlinedTextField(
                value = prompt, onValueChange = onPromptChange, label = { Text(stringResource(R.string.models_inference_test_prompt)) },
                shape = RoundedCornerShape(14.dp), modifier = Modifier.fillMaxWidth(), minLines = 3, enabled = !running,
            )
            NolaActionButton(onClick = if (running) onStop else onRun, enabled = running || prompt.isNotBlank(), destructive = running, modifier = Modifier.heightIn(min = 46.dp)) {
                if (running) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = NolaDialogTokens.destructiveContentColor)
                    Spacer(Modifier.size(8.dp))
                }
                Text(stringResource(if (running) R.string.models_stop else R.string.models_inference_test_run))
            }
            if (firstTokenMs != null || totalMs != null || output.isNotEmpty()) {
                Text(
                    listOfNotNull(
                        firstTokenMs?.let { stringResource(R.string.models_inference_test_first_token, it) },
                        totalMs?.let { stringResource(R.string.models_inference_test_total, it) },
                        output.takeIf(String::isNotEmpty)?.let { stringResource(R.string.models_inference_test_characters, it.codePointCount(0, it.length)) },
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (error != null) Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            if (output.isNotEmpty()) {
                Text(stringResource(R.string.models_inference_test_output), style = MaterialTheme.typography.titleSmall)
                SmoothStreamingMarkdownRenderer(text = output, isStreaming = running)
            }
            Spacer(Modifier.height(NolaSpacing.lg))
        }
    }
}

@Composable
fun ModelActionTile(title: String, subtitle: String, icon: ImageVector, tint: Color, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    NolaCard(modifier = modifier.clickable(enabled = enabled, onClick = onClick)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(34.dp).clip(RoundedCornerShape(NolaRadius.md)).background(tint.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                Icon(icon, null, tint = tint, modifier = Modifier.size(18.dp))
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, softWrap = true)
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, softWrap = true)
            }
            Icon(painterResource(R.drawable.nola_chevron), null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun EndpointConfigSheet(
    loadPresets: suspend () -> List<ModelProviderPreset>,
    currentEndpoint: String, currentApiKey: String, currentModel: String, currentWireProtocol: ModelWireProtocol,
    onSave: (String, String, String, ModelWireProtocol) -> Unit, onDismiss: () -> Unit,
    saving: Boolean = false, error: String? = null,
) {
    var editorDirty by remember { mutableStateOf(false) }
    GuardedEditorSheet(busy = saving, dirty = editorDirty, onDismiss = onDismiss) { requestDismiss ->
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding().padding(24.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(stringResource(R.string.models_endpoint_sheet_title), style = MaterialTheme.typography.titleLarge)
            EndpointConfigFields(currentEndpoint, currentApiKey, currentModel, currentWireProtocol, saving, error, onSave, loadPresets, onDirtyChange = { editorDirty = it })
            TextButton(onClick = requestDismiss, enabled = !saving) { Text(stringResource(R.string.common_cancel)) }
        }
    }
}

internal class EndpointConfigDraft(endpoint: String, key: String, model: String, protocol: ModelWireProtocol) {
    var endpoint by mutableStateOf(endpoint)
    var key by mutableStateOf(key)
    var model by mutableStateOf(model)
        private set
    private var modelFromList = false
    var protocol by mutableStateOf(protocol)

    fun setModelID(value: String, fromList: Boolean = false) {
        model = value
        modelFromList = fromList
    }

    fun clearSuggestedModel() {
        if (modelFromList) setModelID("")
    }

    fun reset() {
        key = ""
        endpoint = ""
        setModelID("")
        protocol = ModelWireProtocol.ChatCompletions
    }
}

internal fun searchRemoteGgufModels(query: String, source: LocalModelDownloadSource = LocalModelDownloadSource.HuggingFace): List<DeviceModelCatalogEntry> =
    when (source) {
        LocalModelDownloadSource.ModelScope -> searchModelScopeGgufModels(query)
        LocalModelDownloadSource.HuggingFace -> searchHuggingFaceGgufModels(query)
    }

private fun selectPreferredGgufFile(files: List<String>): String? =
    files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) && it.contains("Q4_K_M", ignoreCase = true) }
        ?: files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) && it.contains("Q4", ignoreCase = true) }
        ?: files.firstOrNull { it.endsWith(".gguf", ignoreCase = true) }

private fun httpJsonRequest(url: String, method: String = "GET", body: String? = null, headers: Map<String, String> = emptyMap(), followRedirects: Boolean = true): String {
    val conn = (URL(url).openConnection() as HttpURLConnection).apply {
        instanceFollowRedirects = followRedirects; requestMethod = method; connectTimeout = 10_000; readTimeout = 10_000
        setRequestProperty("Accept", "application/json")
        headers.forEach { (k, v) -> setRequestProperty(k, v) }
        if (body != null) { doOutput = true; setRequestProperty("Content-Type", "application/json") }
    }
    return try {
        body?.let { conn.outputStream.use { out -> out.write(it.toByteArray(Charsets.UTF_8)) } }
        val code = conn.responseCode
        if (code !in 200..299) throw IOException("HTTP $code")
        conn.inputStream.bufferedReader().use { it.readText() }
    } finally { conn.disconnect() }
}

private fun ggufCatalogEntry(prefix: String, repoId: String, ggufFile: String, byteSize: Long = 0L) = DeviceModelCatalogEntry(
    id = "$prefix-${repoId.lowercase().replace(Regex("[^a-z0-9._-]+"), "-")}",
    displayName = repoId.substringAfter("/"), publisher = repoId.substringBefore("/"),
    quantization = ggufFile.substringAfterLast('-').removeSuffix(".gguf").take(12).ifBlank { "GGUF" },
    downloadUrl = "https://huggingface.co/$repoId/resolve/main/$ggufFile",
    modelScopeUrl = "https://modelscope.cn/models/$repoId/resolve/master/$ggufFile",
    sha256 = "", byteSize = byteSize, contextWindow = 32_768, recommendedRamBytes = 4L * 1024 * 1024 * 1024, recommended = false,
)

private fun searchHuggingFaceGgufModels(query: String): List<DeviceModelCatalogEntry> =
    parseHuggingFaceGgufSearchResponse(httpJsonRequest("https://huggingface.co/api/models?search=${URLEncoder.encode(query.trim(), "UTF-8")}&filter=gguf&sort=downloads&direction=-1&limit=10"))

internal fun parseHuggingFaceGgufSearchResponse(body: String): List<DeviceModelCatalogEntry> =
    Json.parseToJsonElement(body).jsonArray.mapNotNull { el ->
        val obj = el.jsonObject
        val repoId = obj["id"]?.jsonPrimitive?.content?.takeIf { "/" in it } ?: return@mapNotNull null
        val siblings = obj["siblings"]?.jsonArray?.mapNotNull { it.jsonObject["rfilename"]?.jsonPrimitive?.content }.orEmpty()
        selectPreferredGgufFile(siblings)?.let { ggufCatalogEntry("hf", repoId, it) }
    }

internal data class RemoteRepoFile(val name: String, val sizeBytes: Long = 0L)

private fun searchModelScopeGgufModels(query: String): List<DeviceModelCatalogEntry> {
    val trimmed = query.trim()
    val payload = buildJsonObject {
        put("PageSize", JsonPrimitive(10)); put("PageNumber", JsonPrimitive(1)); put("SortBy", JsonPrimitive("Default"))
        put("Name", JsonPrimitive(if (trimmed.contains("gguf", ignoreCase = true)) trimmed else "$trimmed gguf"))
        put("SingleCriterion", JsonArray(emptyList()))
    }.toString()
    return parseModelScopeGgufSearchResponse(httpJsonRequest("https://modelscope.cn/api/v1/dolphin/models", method = "PUT", body = payload), ::fetchModelScopeRepoFiles)
}

private fun fetchModelScopeRepoFiles(repoId: String): List<RemoteRepoFile> =
    parseModelScopeRepoFilesResponse(httpJsonRequest("https://modelscope.cn/api/v1/models/$repoId/repo/files?Recursive=False"))

internal fun parseModelScopeRepoFilesResponse(body: String): List<RemoteRepoFile> {
    val files = ((Json.parseToJsonElement(body) as? JsonObject)?.get("Data") as? JsonObject)?.get("Files") as? JsonArray ?: return emptyList()
    return files.mapNotNull { el ->
        val obj = el as? JsonObject ?: return@mapNotNull null
        val name = obj["Path"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() } ?: obj["Name"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
        RemoteRepoFile(name, obj["Size"]?.jsonPrimitive?.content?.toLongOrNull() ?: 0L)
    }
}

internal fun parseModelScopeGgufSearchResponse(body: String, fetchRepoFiles: (String) -> List<RemoteRepoFile>): List<DeviceModelCatalogEntry> {
    val data = (Json.parseToJsonElement(body) as? JsonObject)?.get("Data") as? JsonObject ?: return emptyList()
    val models = (data["Model"] as? JsonObject)?.get("Models") as? JsonArray ?: data["Models"] as? JsonArray ?: return emptyList()
    return models.mapNotNull { el ->
        val obj = el as? JsonObject ?: return@mapNotNull null
        val publisher = obj["Path"]?.jsonPrimitive?.content?.trim().orEmpty()
        val name = obj["Name"]?.jsonPrimitive?.content?.trim().orEmpty()
        if (publisher.isBlank() || name.isBlank()) return@mapNotNull null
        val repoId = "$publisher/$name"
        val files = fetchRepoFiles(repoId)
        val ggufFileName = selectPreferredGgufFile(files.map { it.name }) ?: return@mapNotNull null
        ggufCatalogEntry("ms", repoId, ggufFileName, files.firstOrNull { it.name == ggufFileName }?.sizeBytes ?: 0L)
    }
}

internal fun isDirectGgufUrlQuery(query: String): Boolean {
    val q = query.trim()
    return (q.startsWith("https://", ignoreCase = true) || q.startsWith("http://", ignoreCase = true)) && q.contains(".gguf", ignoreCase = true)
}

private fun discoverRemoteModels(endpoint: String, apiKey: String, protocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions, invalidEndpointMessage: String): List<String> {
    val base = endpoint.trim().trimEnd('/')
    require(RemoteModelEndpointURL.isValid(base)) { invalidEndpointMessage }
    return discoverRemoteModelIdsViaCore(base, apiKey, protocol)
}

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun EndpointConfigFields(
    initialEndpoint: String, initialApiKey: String, initialModel: String, initialWireProtocol: ModelWireProtocol,
    saving: Boolean, error: String?, onSave: (String, String, String, ModelWireProtocol) -> Unit,
    loadPresets: suspend () -> List<ModelProviderPreset>,
    onDirtyChange: (Boolean) -> Unit = {},
    draft: EndpointConfigDraft = remember { EndpointConfigDraft(initialEndpoint, initialApiKey, initialModel, initialWireProtocol) },
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var showApiKey by remember(draft) { mutableStateOf(false) }
    var keyCleared by remember(draft) { mutableStateOf(false) }
    var showAdvanced by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    var discovering by remember { mutableStateOf(false) }
    var discoveredModels by remember { mutableStateOf<List<String>>(emptyList()) }
    var discoveryError by remember { mutableStateOf<String?>(null) }
    var discoveryJob by remember { mutableStateOf<Job?>(null) }
    val endpointInvalid = draft.endpoint.isNotBlank() && !RemoteModelEndpointURL.isValid(draft.endpoint)
    fun invalidateDiscovery() { discoveryJob?.cancel(); discoveryJob = null; discovering = false; discoveredModels = emptyList(); discoveryError = null }
    fun changeEndpoint(value: String) {
        if (value == draft.endpoint) return
        invalidateDiscovery()
        if (draft.endpoint.trim().trimEnd('/') != value.trim().trimEnd('/')) {
            draft.clearSuggestedModel()
            if (draft.key.isNotEmpty()) {
                draft.key = ""
                keyCleared = true
            }
            showApiKey = false
        }
        draft.endpoint = value
    }
    var presets by remember { mutableStateOf(emptyList<ModelProviderPreset>()) }
    var presetAttempt by remember { mutableIntStateOf(0) }
    var presetsUnavailable by remember { mutableStateOf(false) }
    LaunchedEffect(presetAttempt) {
        presetsUnavailable = false
        try {
            presets = loadPresets()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            presetsUnavailable = true
        }
    }
    val selectedPreset = remember(draft.endpoint, draft.protocol, presets) {
        val address = draft.endpoint.trim().trimEnd('/')
        presets.firstOrNull { it.endpoint.isNotEmpty() && address == it.endpoint.trimEnd('/') && draft.protocol == it.protocol }
    }
    val needsKey = selectedPreset?.requiresKey == true && draft.key.isBlank()
    LaunchedEffect(draft.endpoint, draft.key, draft.model, draft.protocol) {
        onDirtyChange(draft.endpoint != initialEndpoint || draft.key != initialApiKey || draft.model != initialModel || draft.protocol != initialWireProtocol)
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        var showProviders by remember { mutableStateOf(false) }
        if (presetsUnavailable) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.models_presets_unavailable), Modifier.weight(1f))
                TextButton(onClick = { presetAttempt++ }) { Text(stringResource(R.string.common_retry)) }
            }
        } else {
            Box(Modifier.fillMaxWidth()) {
                OutlinedButton(
                    onClick = { focusManager.clearFocus(); keyboard?.hide(); showProviders = true },
                    enabled = !saving && presets.isNotEmpty(),
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).testTag("model.setup.presets"),
                ) {
                    Text(stringResource(R.string.models_provider_presets), Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurface)
                    if (presets.isEmpty()) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    else Text(selectedPreset?.title ?: stringResource(R.string.models_provider_custom))
                    Icon(Icons.Default.ArrowDropDown, contentDescription = null)
                }
                DropdownMenu(expanded = showProviders, onDismissRequest = { showProviders = false }, modifier = Modifier.heightIn(max = 384.dp)) {
                    presets.forEach { preset ->
                        val selected = preset.id == (selectedPreset?.id ?: "custom")
                        DropdownMenuItem(
                            text = { Text(if (preset.id == "custom") stringResource(R.string.models_provider_custom) else preset.title) },
                            trailingIcon = { if (selected) Icon(Icons.Default.Check, contentDescription = null) },
                            modifier = Modifier.testTag("model.setup.preset." + preset.id),
                            onClick = {
                                showProviders = false
                                if (!selected) {
                                    changeEndpoint(preset.endpoint)
                                    if (draft.protocol != preset.protocol) {
                                        draft.clearSuggestedModel()
                                        invalidateDiscovery()
                                    }
                                    draft.protocol = preset.protocol
                                }
                            },
                        )
                    }
                }
            }
        }
        val fieldColors = OutlinedTextFieldDefaults.colors(
            unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            unfocusedBorderColor = NolaColors.hairlineBorder, focusedBorderColor = MaterialTheme.colorScheme.primary,
        )
        Text(stringResource(R.string.models_setup_endpoint_title), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurface)
        val credentialFields = remember { BringIntoViewRequester() }
        LaunchedEffect(keyCleared) {
            if (keyCleared) {
                withFrameNanos { }
                credentialFields.bringIntoView()
            }
        }
        Column(
            Modifier.fillMaxWidth().bringIntoViewRequester(credentialFields),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                draft.endpoint, ::changeEndpoint, label = { Text(stringResource(R.string.models_base_url)) }, placeholder = { Text("https://api.example.com/v1") },
                shape = RoundedCornerShape(14.dp), colors = fieldColors, singleLine = true, enabled = !saving, isError = endpointInvalid,
                supportingText = if (endpointInvalid) ({ Text(stringResource(R.string.models_endpoint_invalid_url)) }) else null,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false, imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
                modifier = Modifier.fillMaxWidth().testTag("model.setup.endpoint"),
            )
            if (keyCleared) {
                Text(
                    stringResource(R.string.models_setup_key_cleared),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.testTag("model.setup.keyCleared"),
                )
            }
            OutlinedTextField(
                draft.key, {
                    if (draft.key != it) invalidateDiscovery()
                    keyCleared = false
                    draft.key = it
                }, label = { Text(stringResource(R.string.models_api_key)) },
                shape = RoundedCornerShape(14.dp), colors = fieldColors, singleLine = true, enabled = !saving,
                visualTransformation = if (showApiKey) VisualTransformation.None else PasswordVisualTransformation(),
                trailingIcon = { SecretVisibilityToggle(showApiKey, !saving) { showApiKey = !showApiKey } },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
                modifier = Modifier.fillMaxWidth().testTag("model.setup.key"),
            )
        }
        Text(stringResource(R.string.models_setup_pick_model), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurface)
        Text(
            stringResource(if (needsKey) R.string.models_key_needed else R.string.models_setup_discovery_hint),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
        )
        val discoverEmptyMsg = stringResource(R.string.models_discover_empty)
        val discoverFailedMsg = stringResource(R.string.models_discover_failed)
        val invalidEndpointMsg = stringResource(R.string.models_invalid_endpoint_url)
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(
                onClick = {
                    focusManager.clearFocus(); keyboard?.hide(); discoveryJob?.cancel(); discovering = true; discoveryError = null
                    val targetEndpoint = draft.endpoint.trim(); val targetKey = draft.key.trim(); val targetProtocol = draft.protocol
                    discoveryJob = scope.launch {
                        val currentJob = coroutineContext[Job]
                        fun current() = discoveryJob === currentJob && draft.endpoint.trim() == targetEndpoint && draft.key.trim() == targetKey && draft.protocol == targetProtocol
                        try {
                            val found = withContext(Dispatchers.IO) { discoverRemoteModels(targetEndpoint, targetKey, targetProtocol, invalidEndpointMsg) }
                            if (!current()) return@launch
                            discoveredModels = found.distinct()
                            if (found.isEmpty()) discoveryError = discoverEmptyMsg else keyCleared = false
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (e: Exception) {
                            if (!current()) return@launch
                            discoveryError = failureMessageWithDetail(discoverFailedMsg, e, secrets = listOf(targetKey))
                        } finally {
                            if (discoveryJob === currentJob) discovering = false
                        }
                    }
                },
                enabled = !saving && !discovering && !needsKey && draft.endpoint.isNotBlank() && !endpointInvalid, shape = CircleShape, modifier = Modifier.testTag("model.setup.discover"),
            ) {
                if (discovering) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Icon(Icons.Filled.Search, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(if (discoveredModels.isEmpty()) R.string.models_discover else R.string.models_chatgpt_refresh))
            }
            if (discovering) TextButton(onClick = ::invalidateDiscovery) { Text(stringResource(R.string.common_cancel)) }
        }
        discoveryError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        val modelChoices = discoveredModels.ifEmpty { selectedPreset?.suggestedModels.orEmpty() }
        if (modelChoices.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    stringResource(if (discoveredModels.isEmpty()) R.string.models_suggested_choices else R.string.models_discovered_choose),
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                LazyRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(modelChoices, key = { it }) { id ->
                        NolaChoiceFilterChip(selected = draft.model.trim() == id, enabled = !saving, onClick = { draft.setModelID(id, fromList = true) }, label = { Text(id, maxLines = 1, overflow = TextOverflow.Ellipsis) })
                    }
                }
            }
        }
        OutlinedTextField(
            draft.model, { draft.setModelID(it) }, label = { Text(stringResource(R.string.models_default_model_id)) },
            shape = RoundedCornerShape(14.dp), colors = fieldColors, singleLine = true, enabled = !saving,
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { focusManager.clearFocus(); keyboard?.hide() }),
            modifier = Modifier.fillMaxWidth().testTag("model.setup.modelID"),
        )
        NolaDisclosureBar(
            title = stringResource(R.string.models_advanced_settings), subtitle = wireProtocolLabel(draft.protocol),
            expanded = showAdvanced, onToggle = { showAdvanced = !showAdvanced }, enabled = !saving, modifier = Modifier.testTag("model.setup.advanced"),
        )
        AnimatedVisibility(visible = showAdvanced, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ModelWireProtocol.entries.forEach { value ->
                    NolaRadioOption(wireProtocolLabel(value), selected = draft.protocol == value, enabled = !saving) {
                        if (draft.protocol != value) {
                            draft.clearSuggestedModel()
                            invalidateDiscovery()
                            draft.protocol = value
                        }
                    }
                }
            }
        }
        Text(stringResource(R.string.models_manual_setup_summary), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        NolaActionButton(
            onClick = { focusManager.clearFocus(); keyboard?.hide(); onSave(draft.endpoint.trim(), draft.key, draft.model.trim(), draft.protocol) },
            enabled = !saving && !needsKey && RemoteModelEndpointURL.isValid(draft.endpoint) && draft.model.isNotBlank(),
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("model.setup.save"),
        ) {
            if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
            else Text(stringResource(R.string.models_save_and_use))
        }
    }
}

@Composable
internal fun HostPairingSheet(
    onDismiss: () -> Unit, onVerified: (String) -> Unit = { onDismiss() },
    initialUrl: String? = null, initialHostId: String? = null, viewModel: ModelsViewModel = hiltViewModel(),
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    // Only an explicit edit can reuse a credential. A new pairing always starts empty.
    val editCurrent = initialHostId == null && !initialUrl.isNullOrBlank() && initialUrl == state.webHostUrl
    WebHostConfigSheet(
        currentUrl = initialUrl.orEmpty(),
        currentToken = if (editCurrent) state.webHostToken else "",
        currentCertificateSha256 = if (editCurrent) state.webHostCertificateSha256 else "",
        initialImportedHostId = initialHostId, onSave = viewModel::saveWebHostConfig,
        onCancelConnection = viewModel::cancelWebHostConnection, onVerified = onVerified, onDismiss = onDismiss,
    )
}

@Composable
fun WebHostConfigSheet(
    currentUrl: String, currentToken: String, currentCertificateSha256: String,
    onSave: (String, String, String, String?, () -> Unit, (Boolean, String) -> Unit) -> Unit, onDismiss: () -> Unit,
    onCancelConnection: () -> Unit = {}, onVerified: (String) -> Unit = { onDismiss() }, initialImportedHostId: String? = null,
) {
    // A pasted URL can be a complete relay invitation. Keep credentials out of saved instance state.
    var url by remember { mutableStateOf(currentUrl) }
    var token by remember { mutableStateOf("") }
    var certificateSha256 by remember { mutableStateOf(currentCertificateSha256) }
    var invitation by remember { mutableStateOf<MobileInvitation.Ready?>(null) }
    var readingPhoto by remember { mutableStateOf(false) }
    var isConnecting by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    var connectionGeneration by remember { mutableIntStateOf(0) }
    var inlineError by remember { mutableStateOf<String?>(null) }
    var importedSetupOrigin by remember { mutableStateOf(initialImportedHostId?.let { currentUrl }) }
    var importedSetupHostId by remember { mutableStateOf(initialImportedHostId) }
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val isRelayLink = invitation != null
    val editing = !readingPhoto && !isConnecting
    val showCertificate = !isRelayLink && (certificateSha256.isNotBlank() || Uri.parse(url.trim()).scheme.equals("https", ignoreCase = true))
    val dirty = url != currentUrl || token.isNotBlank() || certificateSha256 != currentCertificateSha256
    val canUseSavedToken = currentToken.isNotBlank() && sameWebHostDestination(currentUrl, url)
    val hasExistingConnection = currentUrl.isNotBlank() && currentToken.isNotBlank()
    var manualEntry by rememberSaveable { mutableStateOf(currentUrl.isNotBlank() || currentCertificateSha256.isNotBlank()) }
    val showManual = !isRelayLink && (hasExistingConnection || manualEntry)

    GuardedEditorSheet(busy = isConnecting, dirty = dirty, onDismiss = onDismiss) { requestDismiss ->
        val focus = LocalFocusManager.current
        val keyboard = LocalSoftwareKeyboardController.current
        val tokenFocus = remember { FocusRequester() }
        val pinFocus = remember { FocusRequester() }
        val canSubmit = editing && (isRelayLink || (showManual && url.isNotBlank() && (token.isNotBlank() || canUseSavedToken)))
        var showToken by remember { mutableStateOf(false) }

        fun importPairing(text: String, allowSetup: Boolean) {
            if (isConnecting) return
            keyboard?.hide()
            focus.clearFocus()
            showToken = false
            invitation = null
            if (allowSetup && text.trimStart().startsWith("{")) {
                val setup = WebHostConnectionSetup.decode(text)
                if (setup == null) {
                    inlineError = context.getString(R.string.models_web_host_invalid_setup)
                    return
                }
                manualEntry = true
                importedSetupOrigin = setup.origin
                importedSetupHostId = setup.hostId
                url = setup.origin
                token = setup.token
                certificateSha256 = ""
                inlineError = null
                return
            }
            when (val result = MobileInvitation.read(text)) {
                is MobileInvitation.Ready -> { invitation = result; inlineError = null }
                is MobileInvitation.Failure -> inlineError = context.getString(
                    if (allowSetup && result == MobileInvitation.Failure.Invalid) R.string.models_web_host_invalid_setup else result.message
                )
            }
        }

        DisposableEffect(Unit) {
            onDispose {
                if (isConnecting) {
                    connectionGeneration++
                    if (!saving) onCancelConnection()
                }
            }
        }
        fun submit() {
            if (isConnecting || !canSubmit) return
            focus.clearFocus(); keyboard?.hide(); inlineError = null; isConnecting = true
            val generation = ++connectionGeneration
            val expectedIdentity = if (isRelayLink) null else importedSetupOrigin?.takeIf { sameWebHostOrigin(it, url) }?.let { importedSetupHostId }
            val submittedToken = if (isRelayLink) "" else webHostConnectionToken(currentUrl, currentToken, url, token)
            val address = invitation?.let { relayLogicalOrigin(it.room) } ?: url.trim()
            onSave(invitation?.link ?: address, submittedToken, if (isRelayLink) "" else certificateSha256.trim(), expectedIdentity, {
                if (generation == connectionGeneration) saving = true
            }) { succeeded, message ->
                if (generation == connectionGeneration) {
                    saving = false
                    isConnecting = false
                    if (succeeded) onVerified(address) else inlineError = message
                }
            }
        }
        Column(
            modifier = Modifier.fillMaxWidth().heightIn(max = LocalConfiguration.current.screenHeightDp.dp * 0.92f)
                .imePadding().navigationBarsPadding().padding(horizontal = 24.dp),
        ) {
            Spacer(Modifier.height(20.dp))
            Text(stringResource(R.string.chat_setup_host), Modifier.testTag("models.host.heading"), style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(16.dp))
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).testTag("models.host.fields"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(R.string.models_host_direction), style = MaterialTheme.typography.bodyMedium)
                if (!isRelayLink) {
                    if (!hasExistingConnection) {
                        Text(stringResource(R.string.models_web_host_setup_start), style = MaterialTheme.typography.bodyMedium)
                    }
                    HostQrActions(
                        enabled = editing,
                        onReading = { readingPhoto = it },
                        onCode = { importPairing(it, allowSetup = false) },
                        onError = { inlineError = context.getString(it) },
                    )
                    if (readingPhoto) LinearProgressIndicator(Modifier.fillMaxWidth())
                    OutlinedButton(
                        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp).testTag("models.host.paste"),
                        enabled = editing,
                        onClick = {
                            val text = runCatching { clipboard.getText()?.text }.getOrNull()
                            importPairing(text.orEmpty(), allowSetup = true)
                        },
                    ) {
                        Icon(Icons.Filled.ContentPaste, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(stringResource(R.string.models_web_host_paste_setup), textAlign = TextAlign.Center)
                    }
                    if (!hasExistingConnection) {
                        NolaDisclosureBar(
                            stringResource(R.string.models_web_host_setup_title),
                            expanded = manualEntry,
                            modifier = Modifier.testTag("models.host.manual"),
                            enabled = editing,
                            onToggle = {
                                focus.clearFocus()
                                keyboard?.hide()
                                showToken = false
                                manualEntry = !manualEntry
                                inlineError = null
                            },
                        )
                        if (manualEntry) {
                            Text(stringResource(R.string.models_web_host_setup_lan), style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
                var showAdvancedTls by rememberSaveable { mutableStateOf(certificateSha256.isNotBlank()) }
                val preview = invitation
                if (preview != null) {
                    Text(
                        stringResource(R.string.models_host_invite_number, preview.number),
                        modifier = Modifier.testTag("models.host.invitation").semantics { liveRegion = LiveRegionMode.Polite },
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        stringResource(R.string.models_web_host_relay_detected),
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    TextButton(
                        enabled = !isConnecting,
                        modifier = Modifier.testTag("models.host.clearLink"),
                        onClick = {
                            invitation = null
                            inlineError = null
                        },
                    ) { Text(stringResource(R.string.models_web_host_clear_link)) }
                } else if (showManual) {
                    OutlinedTextField(
                        value = url, enabled = editing, singleLine = true, shape = RoundedCornerShape(14.dp),
                        onValueChange = {
                            if ('#' in it || it.trimStart().startsWith("{") || it.startsWith("nola-worker-relay:", true)) {
                                importPairing(it, allowSetup = true)
                            } else {
                                if (!sameWebHostDestination(url, it)) {
                                    token = ""; certificateSha256 = ""; importedSetupOrigin = null; importedSetupHostId = null
                                }
                                url = it
                                inlineError = null
                            }
                        },
                        label = { Text(stringResource(R.string.models_host_url)) },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false, imeAction = ImeAction.Next),
                        keyboardActions = KeyboardActions(onNext = { tokenFocus.requestFocus() }),
                        modifier = Modifier.fillMaxWidth().testTag("models.host.url"),
                    )
                    OutlinedTextField(
                        value = token, enabled = editing, singleLine = true, shape = RoundedCornerShape(14.dp),
                        onValueChange = {
                            if ('#' in it && "psk=" in it) importPairing(it, allowSetup = false)
                            else { token = it; inlineError = null }
                        }, label = { Text(stringResource(R.string.models_access_token)) },
                        supportingText = if (token.isBlank() && (canUseSavedToken || url.isNotBlank())) ({
                            Text(stringResource(if (canUseSavedToken) R.string.models_host_token_keep else R.string.models_host_token_new))
                        }) else null,
                        trailingIcon = { SecretVisibilityToggle(showToken, editing) { showToken = !showToken } },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = if (showCertificate && showAdvancedTls) ImeAction.Next else ImeAction.Done),
                        keyboardActions = KeyboardActions(onNext = { pinFocus.requestFocus() }, onDone = { submit() }),
                        modifier = Modifier.fillMaxWidth().focusRequester(tokenFocus).testTag("models.host.token"),
                        visualTransformation = if (showToken) VisualTransformation.None else PasswordVisualTransformation(),
                    )
                }
                if (showManual && showCertificate) {
                    NolaDisclosureBar(stringResource(R.string.models_advanced_tls), expanded = showAdvancedTls,
                        onToggle = { showAdvancedTls = !showAdvancedTls }, modifier = Modifier.testTag("models.host.advancedTls"), enabled = editing)
                    AnimatedVisibility(visible = showAdvancedTls, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                        OutlinedTextField(
                            value = certificateSha256, enabled = editing, singleLine = true, shape = RoundedCornerShape(14.dp),
                            onValueChange = {
                                if ('#' in it || it.trimStart().startsWith("{")) {
                                    importPairing(it, allowSetup = true)
                                    return@OutlinedTextField
                                }
                                certificateSha256 = it; inlineError = null
                                if (it.isBlank() && !Uri.parse(url.trim()).scheme.equals("https", ignoreCase = true)) { focus.clearFocus(); keyboard?.hide() }
                            },
                            label = { Text(stringResource(R.string.models_certificate_sha256_optional)) },
                            supportingText = { Text(stringResource(R.string.models_certificate_sha256_help)) },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, autoCorrectEnabled = false, imeAction = ImeAction.Done),
                            keyboardActions = KeyboardActions(onDone = { submit() }),
                            modifier = Modifier.fillMaxWidth().focusRequester(pinFocus).testTag("models.host.certificateSha256"),
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(MaterialTheme.colorScheme.primary.copy(alpha = 0.06f))
                        .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp)).padding(NolaSpacing.md),
                    horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalAlignment = Alignment.Top,
                ) {
                    Icon(Icons.Filled.Security, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
                    Text(stringResource(R.string.models_web_host_trust_explanation), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f))
                }
                Spacer(Modifier.height(6.dp))
            }

            AnimatedVisibility(visible = inlineError != null, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                inlineError?.let { message ->
                    Text(
                        message,
                        modifier = Modifier.fillMaxWidth().heightIn(max = 96.dp).verticalScroll(rememberScrollState())
                            .semantics { liveRegion = LiveRegionMode.Polite }.padding(vertical = NolaSpacing.sm).testTag("models.host.feedback"),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error,
                    )
                }
            }

            val actionRes = when {
                saving -> R.string.onboarding_guide_action_saving
                isConnecting -> R.string.models_web_host_checking
                !isRelayLink && !dirty && canUseSavedToken -> R.string.models_verify_again
                else -> R.string.models_save_and_verify
            }
            val cancelLabel = stringResource(if (isConnecting) R.string.models_cancel_host_verification else R.string.common_cancel)
            val onCancelClick: () -> Unit = {
                if (!saving) {
                    if (isConnecting) { connectionGeneration++; onCancelConnection(); isConnecting = false }
                    else requestDismiss()
                }
            }
            val primaryBtn: @Composable (Modifier) -> Unit = { btnMod ->
                NolaActionButton(onClick = ::submit, enabled = canSubmit, modifier = btnMod.heightIn(min = 46.dp).testTag("models.host.verify")) {
                    if (isConnecting) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current); Spacer(Modifier.width(6.dp)) }
                    Text(stringResource(actionRes), textAlign = TextAlign.Center)
                }
            }
            val cancelBtn: @Composable (Modifier) -> Unit = { btnMod ->
                TextButton(onClick = onCancelClick, enabled = !saving, modifier = btnMod) { Text(cancelLabel, textAlign = TextAlign.Center) }
            }
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                if (maxWidth < 340.dp) Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) { primaryBtn(Modifier.fillMaxWidth()); cancelBtn(Modifier.fillMaxWidth()) }
                else Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) { cancelBtn(Modifier.weight(1f)); primaryBtn(Modifier.weight(1f)) }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun ChatGptAccountCard(
    status: AndroidApplicationRuntime.ChatGptPlanStatus?, busy: Boolean, error: String?, selectedModelId: String?,
    onSignIn: () -> Unit, onReopenUrl: (String) -> Unit, onCancel: () -> Unit, onRefresh: () -> Unit, onSignOut: () -> Unit,
    onSelectModel: (String, String) -> Unit,
) {
    val isDark = NolaColors.isDark
    val brandGreen = if (isDark) Color(0xFF10A37F) else Color(0xFF0A755A)
    val stateName = status?.state ?: "signed_out"
    NolaCard {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(
                Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(brandGreen.copy(alpha = if (isDark) 0.20f else 0.12f))
                    .border(0.75.dp, brandGreen.copy(alpha = 0.28f), RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) { Text("G", style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.Bold), color = brandGreen) }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.models_chatgpt_title), style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold), color = MaterialTheme.colorScheme.onSurface)
                Text(
                    if (stateName == "connected" && !status?.account.isNullOrBlank()) status?.account.orEmpty() else stringResource(R.string.models_chatgpt_subtitle),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
            if (stateName == "connected") Box(Modifier.size(8.dp).clip(CircleShape).background(brandGreen))
        }
        if (!error.isNullOrBlank()) Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        when (stateName) {
            "pending" -> Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                Text(stringResource(R.string.models_chatgpt_pending), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
                status?.authorizationUrl?.let { url -> TextButton(onClick = { onReopenUrl(url) }) { Text(stringResource(R.string.models_chatgpt_reopen)) } }
                TextButton(onClick = onCancel) { Text(stringResource(R.string.common_cancel), color = MaterialTheme.colorScheme.error) }
            }
            "connected" -> {
                val models = status?.models.orEmpty()
                if (models.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        models.forEach { item ->
                            val isCurrent = selectedModelId == item.id
                            val shape = RoundedCornerShape(11.dp)
                            Row(
                                modifier = Modifier.fillMaxWidth().clip(shape)
                                    .background(if (isCurrent) brandGreen.copy(alpha = 0.12f) else NolaColors.rowFill, shape)
                                    .clickable { onSelectModel(item.id, item.name) }.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(item.name, style = MaterialTheme.typography.bodyMedium.copy(fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium),
                                    color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                if (isCurrent) Icon(Icons.Filled.Check, null, tint = brandGreen, modifier = Modifier.size(18.dp))
                                else Text(stringResource(R.string.models_chatgpt_use), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = brandGreen)
                            }
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedButton(onClick = onRefresh, enabled = !busy, modifier = Modifier.weight(1f).heightIn(min = 44.dp)) {
                        Text(stringResource(R.string.models_chatgpt_refresh), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    OutlinedButton(onClick = onSignOut, enabled = !busy, modifier = Modifier.weight(1f).heightIn(min = 44.dp),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error)) {
                        Text(stringResource(R.string.models_chatgpt_sign_out), maxLines = 1)
                    }
                }
            }
            else -> NolaActionButton(onClick = onSignIn, enabled = !busy, modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp).testTag("models.chatgpt.sign_in")) {
                if (busy) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp); Spacer(Modifier.width(8.dp)) }
                Text(stringResource(R.string.models_chatgpt_sign_in_button))
            }
        }
    }
}

@Composable
private fun HostStatusSubtitleRow(online: Boolean, text: String, dotSize: Dp, style: TextStyle) {
    val onlineGreen = HostOnlineGreen
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
        Box(Modifier.size(dotSize).clip(CircleShape).background(if (online) onlineGreen else MaterialTheme.colorScheme.outline))
        Text(text, style = style, color = if (online) onlineGreen else MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SecretVisibilityToggle(visible: Boolean, enabled: Boolean, onToggle: () -> Unit) {
    IconButton(onClick = onToggle, enabled = enabled) {
        Icon(if (visible) Icons.Filled.VisibilityOff else Icons.Filled.Visibility, stringResource(if (visible) R.string.models_hide_secret else R.string.models_show_secret))
    }
}

@Composable
private fun wireProtocolLabel(protocol: ModelWireProtocol): String = when (protocol) {
    ModelWireProtocol.Responses -> stringResource(R.string.models_protocol_responses)
    ModelWireProtocol.Anthropic -> "Anthropic Messages"
    ModelWireProtocol.Gemini -> "Google Gemini"
    ModelWireProtocol.ChatCompletions -> stringResource(R.string.models_protocol_chat_completions)
}
