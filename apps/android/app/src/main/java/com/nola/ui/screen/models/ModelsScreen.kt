package com.nola.ui.screen.models

import android.content.Intent
import android.net.Uri
import android.text.format.Formatter
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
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
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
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
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.data.local.CorePresentationPolicy
import com.nola.data.local.OnCoreChange
import com.nola.data.local.ApiModelCatalog
import com.nola.data.local.parseModelNames
import com.nola.domain.model.contextSize
import com.nola.ui.screen.failureMessageWithDetail
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.remote.dto.HostModelProfileDto
import com.nola.data.local.datastore.inferWebHostTransportTag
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
import com.nola.llm.provider.discoverRemoteModelsViaCore
import com.nola.ui.components.*
import com.nola.ui.theme.NolaIcons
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
internal const val MODEL_HOST_CONNECTION_TEST_TAG = "models.connection.host"

// Keep existing automation IDs independent of the visible tab order.
enum class ConnectionSection(val label: Int, val testId: Int) {
    Computer(R.string.models_web_host, 2),
    Providers(R.string.models_service_tab, 0),
    Local(R.string.models_local_models, 1),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ModelsScreen(
    viewModel: ModelsViewModel = hiltViewModel(),
    initialSection: ConnectionSection = ConnectionSection.Providers,
    computerChats: (@Composable (dismiss: () -> Unit, connect: () -> Unit) -> Unit)? = null,
    onBack: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val openChatGptUrl: (String) -> Unit = { url ->
        runCatching {
            val uri = Uri.parse(url)
            require(uri.scheme == "https" && uri.host == "auth.openai.com" && uri.userInfo == null &&
                (uri.port == -1 || uri.port == 443) && uri.fragment == null &&
                (uri.path == "/oauth/authorize" || uri.path == "/api/accounts/authorize"))
            context.startActivity(Intent(Intent.ACTION_VIEW, uri))
        }.onFailure { viewModel.reportChatGptBrowserFailure() }
    }
    val manageHostModels = {
        viewModel.openHostMessagingManagement("/models?tab=api") { target ->
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(target))) }
                .onFailure(viewModel::reportHostManagementLaunchFailure)
        }
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val pairing by viewModel.computerPairing.collectAsStateWithLifecycle(initialValue = null)
    LaunchedEffect(viewModel) { viewModel.syncSavedComputers() }
    OnCoreChange("models") { viewModel.loadModels(silent = true) }
    // The inventory can outlive a rename on another screen. Resolve labels
    // against the current paired identity, never by address or list position.
    val names = pairing?.namesByHost.orEmpty()
    val computers = remember(state.savedWebHosts, names) {
        state.savedWebHosts.map { profile ->
            val label = names[profile.identity] ?: profile.computerName
            if (profile.displayName == label) profile else profile.copy(displayName = label)
        }
    }
    val activeComputerName = computers.firstOrNull {
        it.id == state.activeWebHostId && it.address == state.webHostUrl && it.pin == state.webHostCertificateSha256
    }?.displayName ?: stringResource(R.string.models_web_host)
    var sourceTab by rememberSaveable { mutableStateOf(initialSection) }
    var confirmDisconnectAddress by rememberSaveable { mutableStateOf<String?>(null) }
    var showWebHostSheet by rememberSaveable { mutableStateOf(false) }
    var showDirectory by remember { mutableStateOf(false) }
    // A saved tab keeps its ViewModel alive. Only scan while the computer
    // picker itself is visible, and never auto-restart when returning to it.
    if (sourceTab == ConnectionSection.Computer && !showWebHostSheet && !showDirectory) {
        // A quick Home → return can resume without ever reaching ON_STOP.
        LifecycleResumeEffect(viewModel) {
            onPauseOrDispose { viewModel.stopLanDiscovery() }
        }
    }
    var pairingForHandoff by rememberSaveable { mutableStateOf(false) }
    var openDirectoryAfterPairing by remember { mutableStateOf(false) }
    var prefillHostUrl by rememberSaveable { mutableStateOf<String?>(null) }
    var prefillHostId by rememberSaveable { mutableStateOf<String?>(null) }
    var hostDetailSheetTab by rememberSaveable { mutableStateOf<Int?>(null) }
    var renameTargetHostId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameHostDraft by rememberSaveable { mutableStateOf("") }
    var capabilityTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var capabilityError by rememberSaveable { mutableStateOf<String?>(null) }
    var savingCapabilities by remember { mutableStateOf(false) }
    var modelToDeleteId by rememberSaveable { mutableStateOf<String?>(null) }
    val allKnownModels = state.configuredApiModels + state.installedLocalModels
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
        switching = state.switching, onSwitch = viewModel::switchModel,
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

    LaunchedEffect(openDirectoryAfterPairing) {
        if (openDirectoryAfterPairing) {
            withFrameNanos { }
            openDirectoryAfterPairing = false
            showDirectory = true
        }
    }
    fun pairForHandoff() {
        showDirectory = false
        pairingForHandoff = true
        openHostSheet(null, null)
    }
    if (showDirectory) computerChats?.invoke({ showDirectory = false }, ::pairForHandoff)
    if (showWebHostSheet) {
        val close: () -> Unit = {
            showWebHostSheet = false
            pairingForHandoff = false
            prefillHostUrl = null
            prefillHostId = null
        }
        HostPairingSheet(
            initialUrl = prefillHostUrl, initialHostId = prefillHostId,
            selectAsDefault = !pairingForHandoff,
            onDismiss = close,
            onVerified = {
                openDirectoryAfterPairing = pairingForHandoff
                close()
            },
            viewModel = viewModel,
        )
    }

    renameTargetHostId?.let { targetId ->
        state.savedWebHosts.firstOrNull { it.id == targetId }?.let { targetHost ->
            NolaAlertDialog(
                onDismissRequest = { renameTargetHostId = null },
                title = { Text(stringResource(R.string.host_roster_rename_title)) },
                text = {
                    NolaTextField(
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
        val profiles = state.hostModelProfiles.ifEmpty { state.hostModelNames.map { HostModelProfileDto(profileId = it, displayName = it, modelName = it) } }
        HostWorkspaceAndModelsSheet(
            directoryHostKey = state.workspaceGeneration.takeIf { state.switchingWebHostId == null },
            hostDisplayName = activeComputerName, hostOnline = state.activeHostOnline, initialTab = initialTab,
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
            currentWireProtocol = editing.wireProtocol, saving = state.savingEndpoint || state.activatingModelId != null,
            error = state.endpointSaveError, onClearError = viewModel::clearEndpointSaveError,
            onSave = { form -> viewModel.saveApiEndpoint(form) { viewModel.dismissEditApiModel() } },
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

    val sectionState = rememberSaveableStateHolder()
    val tabHaptics = rememberNolaHaptics()
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val undoHost = remember { SnackbarHostState() }
    val undoLabel = rememberModelChoiceStrings()("undo")
    LaunchedEffect(state.switchNotice) {
        val notice = state.switchNotice ?: return@LaunchedEffect
        val answer = undoHost.showSnackbar(notice.text, actionLabel = undoLabel, duration = SnackbarDuration.Long)
        if (answer == SnackbarResult.ActionPerformed) viewModel.undoSwitch(notice) else viewModel.forgetSwitch(notice)
    }
    Box(Modifier.fillMaxSize()) {
    Column(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).imePadding(),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(Modifier.widthIn(max = 720.dp).fillMaxWidth().displayCutoutPadding().padding(horizontal = nolaPageGutter())) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (onBack != null) {
                    IconButton(onClick = onBack, modifier = Modifier.size(48.dp)) {
                        Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                            Icon(NolaIcons.Back, stringResource(R.string.common_back), Modifier.size(19.dp))
                        }
                    }
                }
                NolaRootPageTitle(stringResource(R.string.tab_connections), Modifier.weight(1f)) {
                    val refreshLabel = stringResource(R.string.common_refresh)
                    val loadingLabel = stringResource(R.string.models_loading)
                        NolaIconButton(
                            label = refreshLabel, enabled = !state.isLoading,
                            onClick = {
                                viewModel.loadModels(retry = true)
                                if (sourceTab == ConnectionSection.Providers) viewModel.loadProviderInformation()
                            },
                            modifier = Modifier.size(48.dp).testTag("models.refresh").semantics {
                                contentDescription = refreshLabel
                                if (state.isLoading) stateDescription = loadingLabel
                            },
                        ) {
                            Box(Modifier.size(38.dp), contentAlignment = Alignment.Center) {
                                if (state.isLoading) {
                                    CircularProgressIndicator(
                                        Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onSurface,
                                        trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.28f), strokeCap = StrokeCap.Round,
                                    )
                                } else {
                                    Icon(NolaIcons.Refresh, null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.onSurface)
                                }
                            }
                        }
                }
            }
            NolaSlidingTabs(
                items = ConnectionSection.entries, selected = sourceTab,
                tag = { "connections.section.${it.testId}" }, title = { stringResource(it.label) },
                modifier = Modifier.padding(top = NolaSpacing.sm, bottom = NolaSpacing.xs),
            ) { section ->
                if (sourceTab != section) {
                    focus.clearFocus()
                    keyboard?.hide()
                    tabHaptics.selection()
                    viewModel.clearConnectionStatus()
                    sourceTab = section
                }
            }
        }
        ConnectionResult(state, viewModel::clearConnectionStatus)
        // Change the content under a stationary header. Each section owns its
        // scroll viewport, so the incoming form never moves the outgoing page.
        AnimatedContent(
            targetState = sourceTab, modifier = Modifier.weight(1f).fillMaxWidth(),
            transitionSpec = {
                (fadeIn(nolaTween(NolaMotion.base)) + scaleIn(nolaTween(NolaMotion.slow), initialScale = 0.988f))
                    .togetherWith(fadeOut(nolaTween(NolaMotion.fast))).using(null)
            },
            label = "models-source-tab-body",
        ) { activeTab ->
            sectionState.SaveableStateProvider(activeTab) {
                // Keep the gap below the tabs or result even when a saved form
                // collapses and the list is still scrolled partway down.
                NolaPage(
                    modifier = Modifier.padding(top = NolaSpacing.md),
                    scrollKey = activeTab,
                    topPadding = 0.dp,
                ) {
                    when (activeTab) {
                        ConnectionSection.Providers -> {
                            LaunchedEffect(viewModel) { viewModel.loadProviderInformation() }
                            val (accounts, endpoints) = remember(state.configuredApiModels) {
                                state.configuredApiModels.partition { it.isChatGptPlan }
                            }
                            val accountModels = remember(accounts) { accounts.associateBy { it.selectionId } }
                            var showAddApiForm by rememberSaveable { mutableStateOf(false) }
                            val draft = viewModel.connectionDraft
                            NolaGroup {
                                NolaSetupRow(
                                    icon = NolaIcons.Key,
                                    title = stringResource(R.string.models_connections_api_title),
                                    detail = if (!showAddApiForm && draft.hasChanges) stringResource(R.string.chat_draft)
                                        else stringResource(R.string.models_connections_api_detail),
                                    modifier = Modifier.testTag(MODEL_API_CONNECTION_TEST_TAG).clickable(
                                        role = Role.Button, enabled = !state.savingEndpoint,
                                        onClickLabel = stringResource(if (showAddApiForm) R.string.models_connections_api_hide else R.string.models_connections_api_cta),
                                    ) {
                                        if (showAddApiForm) {
                                            focus.clearFocus()
                                            keyboard?.hide()
                                        }
                                        showAddApiForm = !showAddApiForm
                                    },
                                ) { NolaDisclosureChevron(expanded = showAddApiForm) }
                                AnimatedVisibility(visible = showAddApiForm, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                                    Column(
                                        Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.lg),
                                        verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
                                    ) {
                                        EndpointConfigFields(
                                            loadPresets = viewModel::providerPresets,
                                            initialEndpoint = "", initialApiKey = "", initialModel = "",
                                            initialWireProtocol = ModelWireProtocol.ChatCompletions,
                                            saving = state.savingEndpoint || state.activatingModelId != null,
                                            error = if (state.editingApiConfig == null) state.endpointSaveError else null, draft = viewModel.connectionDraft,
                                            onClearError = viewModel::clearEndpointSaveError,
                                            onSave = { form -> viewModel.saveApiEndpoint(form) { showAddApiForm = false } },
                                        )
                                    }
                                }
                                NolaGroupDivider(inset = 72.dp)
                                ChatGptAccountSection(
                                    status = state.chatGptPlan, busy = state.chatGptPlanBusy, error = state.chatGptPlanError,
                                    selectedModelId = state.selectedModelId, onSignIn = { viewModel.startChatGptSignIn(openChatGptUrl) },
                                    onReopenUrl = openChatGptUrl, onCancel = viewModel::cancelChatGptSignIn,
                                    onRefresh = viewModel::refreshChatGptModels, onSignOut = viewModel::disconnectChatGptAccount,
                                    onSelectModel = viewModel::selectChatGptModel,
                                    modelActions = { id ->
                                        accountModels[id]?.let { model ->
                                            ModelRowOverflowButton(
                                                model = model, isAnyActivating = state.activatingModelId != null || state.chatGptPlanBusy,
                                                isRunning = false, onEdit = null, onDeleteLocal = null, onCapabilities = null,
                                                onTest = { viewModel.openModelTest(model) }, onParams = { viewModel.openParameters(model) },
                                            )
                                        }
                                    },
                                )
                            }
                            if (!state.hasLoaded && state.isLoading) return@NolaPage
                            if (endpoints.isNotEmpty()) {
                                renderModelListCard(
                                    title = stringResource(R.string.models_configured_endpoint_models), models = endpoints,
                                    onEdit = viewModel::openEditApiModel, onDeleteLocal = { modelToDeleteId = it.selectionId },
                                    onCapabilities = { capabilityError = null; capabilityTargetId = it.selectionId },
                                )
                            }
                            ModelConnectionsSection(
                                state, viewModel::loadConnectionInventory,
                                connectHost = { sourceTab = ConnectionSection.Computer; openHostSheet(null, null) }, manageHost = manageHostModels,
                            )
                        }
                        ConnectionSection.Local -> {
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
                        ConnectionSection.Computer -> {
                            if (!state.hasLoaded && state.isLoading && pairing?.displayName != null) return@NolaPage
                            val paired = pairing?.let { it.displayName != null } ?: state.savedWebHosts.any { it.identity.isNotBlank() }
                            val chooseChat: (() -> Unit)? = if (computerChats == null) null else {
                                { if (paired) showDirectory = true else pairForHandoff() }
                            }
                            state.webHostModel?.let { webHostModel ->
                                ActiveHostOverviewCard(
                                    hostName = activeComputerName, online = state.activeHostReachable,
                                    transportTag = state.activeHostTransportTag ?: state.verifiedHostTransport?.let {
                                        inferWebHostTransportTag(state.webHostUrl, it)
                                    },
                                    latencyMs = state.activeHostLatencyMs,
                                    workspaceRoot = state.hostWorkspaceRoot, isScratchWorkspace = state.hostIsScratchWorkspace,
                                    defaultModelName = state.hostDefaultModelName ?: state.hostModelNames.firstOrNull(),
                                    modelCount = state.hostModelNames.size, isSelected = pairing?.defaultForNewChats == true,
                                    activating = state.activatingModelSource == ModelInfo.ModelSource.WebHost,
                                    onActivate = { viewModel.selectModel(webHostModel) }, onChooseChat = chooseChat,
                                    onOpenWorkspacePicker = { hostDetailSheetTab = 0 }, onOpenModelsSheet = { hostDetailSheetTab = 1 },
                                    onEditConnection = { openHostSheet(state.webHostUrl, null) },
                                )
                            }
                            val hasActive = state.webHostModel != null
                            val inactiveHosts = computers.filter { !hasActive || it.id != state.activeWebHostId }
                            if (inactiveHosts.isNotEmpty()) {
                                SavedWebHostsCard(
                                    hosts = inactiveHosts, reachability = state.hostReachability, switchingHostId = state.switchingWebHostId,
                                    onSwitch = viewModel::switchWebHost,
                                    onPairAgain = { host ->
                                        openHostSheet(host.address.takeUnless(::isRelayLogicalOrigin), host.identity)
                                    },
                                    onRename = { host -> renameTargetHostId = host.id; renameHostDraft = host.displayName },
                                    onRemove = viewModel::removeSavedWebHost,
                                )
                            }
                            PairComputerSection(
                                hasActive = hasActive, onAdd = { openHostSheet(null, null) },
                                onChooseChat = if (hasActive) null else chooseChat,
                                searching = state.lanDiscoverySearching, discoveredHosts = state.discoveredLanHosts,
                                onToggleScan = viewModel::toggleLanDiscovery,
                                onPairDiscovered = { host -> viewModel.stopLanDiscovery(); openHostSheet(host.origin, host.hostId) },
                            )
                            if (hasActive) {
                                HostManagementSection(
                                    relay = isRelayLogicalOrigin(state.webHostUrl), opening = state.openingHostManagement,
                                    onManage = manageHostModels, onDisconnect = { confirmDisconnectAddress = state.webHostUrl },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
    SnackbarHost(undoHost, Modifier.align(Alignment.BottomCenter).padding(NolaSpacing.lg))
    }
}

@Composable
private fun ConnectionResult(state: ModelsUiState, clear: () -> Unit) {
    val notice = state.connectionTestResult?.takeIf { it.isNotBlank() }?.let { it to (state.connectionTestSucceeded != false) }
    // Keep the outgoing text through the exit animation, including when a
    // section change clears the status immediately.
    AnimatedContent(
        targetState = notice,
        modifier = Modifier.widthIn(max = 720.dp).padding(horizontal = nolaPageGutter()),
        transitionSpec = {
            (fadeIn(nolaTween(NolaMotion.base)) togetherWith fadeOut(nolaTween(NolaMotion.fast)))
                .using(SizeTransform { _, _ -> nolaTween(NolaMotion.disclosure) })
        },
        label = "connection-result",
    ) { message ->
        if (message != null) {
            val (result, success) = message
            val statusTint = if (success) NolaColors.success else MaterialTheme.colorScheme.error
            Row(
                modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }
                    .padding(top = NolaSpacing.sm)
                    .clip(RoundedCornerShape(NolaRadius.lg)).background(MaterialTheme.colorScheme.surface)
                    .padding(start = NolaSpacing.lg, end = NolaSpacing.xs),
                horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(if (success) NolaIcons.Check else NolaIcons.Error, null, tint = statusTint, modifier = Modifier.size(18.dp))
                Text(result, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f).padding(vertical = NolaSpacing.sm))
                IconButton(onClick = clear, modifier = Modifier.size(NolaSize.rowCompact)) {
                    Icon(NolaIcons.Close, stringResource(R.string.common_close), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(17.dp))
                }
            }
        }
    }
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

    ConnectionFormGroup(stringResource(R.string.models_download_models)) {
        NolaSlidingTabs(
            items = LocalModelDownloadSource.entries, selected = state.downloadSource,
            title = { it.label }, tag = { "models.local.source.${it.name}" },
        ) { source ->
            tabHaptics.selection()
            viewModel.setDownloadSource(source)
            if (localSearchQuery.isNotBlank()) triggerLocalSearch(source)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            NolaListSearch(
                value = localSearchQuery,
                placeholder = stringResource(R.string.models_local_search_hint),
                onValueChange = {
                    localSearchQuery = it
                    if (it.isBlank()) { localSearchJob?.cancel(); remoteLocalEntries = emptyList(); localSearchError = null; localSearching = false }
                },
                onSearch = { triggerLocalSearch() },
                onClear = { localSearchJob?.cancel(); localSearchQuery = ""; remoteLocalEntries = emptyList(); localSearchError = null; localSearching = false },
                modifier = Modifier.weight(1f).testTag("models.local.search"),
            )
            if (localSearching) Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp) }
            else if (localSearchQuery.isNotBlank()) {
                val isDirect = isDirectGgufUrlQuery(localSearchQuery)
                IconButton(onClick = { triggerLocalSearch() }) {
                    Icon(if (isDirect) NolaIcons.Download else NolaIcons.Arrow,
                        stringResource(if (isDirect) R.string.models_local_import_url else R.string.common_search), Modifier.size(20.dp))
                }
            }
        }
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
fun ModelListCard(
    title: String, models: List<ModelInfo>, selectedModelId: String?, selectedModelSource: ModelInfo.ModelSource?,
    activatingModelId: String?, activatingModelSource: ModelInfo.ModelSource?, runningLocalModelId: String? = null,
    onSelect: (ModelInfo) -> Unit, onStartLocal: ((ModelInfo) -> Unit)? = null, onEdit: ((ModelInfo) -> Unit)? = null,
    onDeleteLocal: ((ModelInfo) -> Unit)? = null, onTest: ((ModelInfo) -> Unit)? = null,
    onCapabilities: ((ModelInfo) -> Unit)? = null, onParams: (ModelInfo) -> Unit,
    switching: Map<String, Boolean> = emptyMap(), onSwitch: ((ModelInfo, Boolean) -> Unit)? = null,
) {
    NolaGroup(title) {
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
                    onParams = { onParams(model) }, isOn = switching[model.selectionId] ?: model.enabled,
                    onSwitch = onSwitch?.takeIf { model.source == ModelInfo.ModelSource.Cloud }?.let { action -> { on -> action(model, on) } },
                )
            }
            if (index != models.lastIndex) NolaGroupDivider(inset = 64.dp)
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
    var imageGeneration by remember(model.profileId) { mutableStateOf(initial.imageGeneration) }
    var videoGeneration by remember(model.profileId) { mutableStateOf(initial.videoGeneration) }
    var reasoning by remember(model.profileId) { mutableStateOf(initial.reasoning) }
    var samplingParameters by remember(model.profileId) { mutableStateOf(initial.samplingParameters) }
    var outputField by remember(model.profileId) { mutableStateOf(initial.chatOutputTokenField) }
    val dirty = toolCalls != initial.toolCalls || imageInput != initial.imageInput ||
        imageGeneration != initial.imageGeneration || videoGeneration != initial.videoGeneration ||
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
                Triple(R.string.models_execution_image_generation, imageGeneration, { v: Boolean -> imageGeneration = v }),
                Triple(R.string.models_execution_video_generation, videoGeneration, { v: Boolean -> videoGeneration = v }),
                Triple(R.string.thinking_process, reasoning, { v: Boolean -> reasoning = v }),
                Triple(R.string.models_execution_sampling, samplingParameters, { v: Boolean -> samplingParameters = v }),
            ).forEach { (label, checked, update) ->
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm)).toggleable(checked, enabled = !saving, role = Role.Switch, onValueChange = update).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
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
                    onClick = {
                        onSave(initial.copy(
                            toolCalls = toolCalls, imageInput = imageInput,
                            imageGeneration = imageGeneration, videoGeneration = videoGeneration,
                            reasoning = reasoning, samplingParameters = samplingParameters,
                            samplingRequiresNoReasoning = initial.samplingRequiresNoReasoning && reasoning && samplingParameters,
                            chatOutputTokenField = outputField,
                        ))
                    },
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
            Text("${DeviceModelCatalog.formatGb(entry.byteSize)} · ${entry.quantization} · ${contextSize(entry.contextWindow.toLong())}",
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
            installed -> NolaBadge(stringResource(R.string.models_installed), icon = NolaIcons.Check)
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
    isOn: Boolean = true, onSwitch: ((Boolean) -> Unit)? = null,
) {
    val (sourceIcon, sourceTint, detailRes) = when (model.source) {
        ModelInfo.ModelSource.Cloud -> Triple(NolaIcons.Cloud, MaterialTheme.colorScheme.primary, R.string.models_cloud_detail)
        ModelInfo.ModelSource.Local -> Triple(NolaIcons.Tune, MaterialTheme.colorScheme.tertiary, R.string.models_local_detail)
        ModelInfo.ModelSource.WebHost -> Triple(NolaIcons.Shield, NolaColors.success, R.string.models_web_host_detail)
    }
    val haptics = rememberNolaHaptics()
    // The whole row selects the model; the trailing side only reports state.
    Row(
        Modifier.fillMaxWidth().testTag(MODEL_ROW_TEST_TAG_PREFIX + model.selectionId)
            .selectable(selected = isSelected, enabled = !isAnyActivating && isOn, role = Role.RadioButton, onClick = onClick)
            .heightIn(min = 60.dp).padding(start = NolaSpacing.lg, end = NolaSpacing.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // The mark of the model in use stands where the icon of its kind is, so the name keeps its room.
        val markTint = if (isSelected) MaterialTheme.colorScheme.onPrimary else if (isOn) sourceTint else MaterialTheme.colorScheme.onSurfaceVariant
        val markFill = if (isSelected) MaterialTheme.colorScheme.primary else markTint.copy(alpha = 0.10f)
        Box(Modifier.size(36.dp).clip(RoundedCornerShape(NolaRadius.md)).background(markFill), contentAlignment = Alignment.Center) {
            if (isActivating) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            else Icon(if (isSelected) NolaIcons.Check else sourceIcon, if (isSelected) stringResource(R.string.models_selected) else null, tint = markTint, modifier = Modifier.size(18.dp))
        }
        Column(Modifier.weight(1f).padding(horizontal = NolaSpacing.md, vertical = NolaSpacing.sm).testTag(MODEL_ROW_COPY_TEST_TAG_PREFIX + model.selectionId)) {
            Text(model.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (isOn) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
            val route = model.endpointHost?.let { host ->
                model.endpointProtocol?.let { "$host · " + wireProtocolLabel(it) } ?: host
            }
            Text(route ?: stringResource(detailRes), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Row(Modifier.testTag(MODEL_ROW_ACTIONS_TEST_TAG_PREFIX + model.selectionId), verticalAlignment = Alignment.CenterVertically) {
            if (onSwitch != null) NolaSwitch(
                checked = isOn, onCheckedChange = onSwitch,
                modifier = Modifier.testTag("models.switch." + model.selectionId).semantics { contentDescription = model.name },
            )
            if (model.source == ModelInfo.ModelSource.Local && onStartLocal != null) {
                TextButton(onClick = { if (isRunning) haptics.warning() else haptics.primaryAction(); onStartLocal() }, enabled = !isAnyActivating) {
                    Text(stringResource(if (isRunning) R.string.models_stop else R.string.models_start))
                }
            }
            if (model.source != ModelInfo.ModelSource.WebHost) ModelRowOverflowButton(model, isAnyActivating, isRunning, onEdit, onDeleteLocal, onTest, onCapabilities, onParams)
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
        ) { Icon(NolaIcons.More, stringResource(R.string.intelligence_more)) }
        NolaMenu(expanded = overflowExpanded, onDismissRequest = { overflowExpanded = false }) {
            @Composable
            fun menuItem(labelRes: Int, enabled: Boolean = true, destructive: Boolean = false, icon: @Composable () -> Unit, onClick: () -> Unit) {
                val color = if (!destructive) Color.Unspecified else MaterialTheme.colorScheme.error.copy(alpha = if (enabled) 1f else 0.38f)
                DropdownMenuItem(text = { Text(stringResource(labelRes), color = color) }, leadingIcon = icon, enabled = enabled, onClick = { overflowExpanded = false; onClick() })
            }
            if (onEdit != null) menuItem(R.string.intelligence_edit, icon = { Icon(NolaIcons.Edit, null, Modifier.size(18.dp)) }, onClick = onEdit)
            menuItem(R.string.common_parameters, icon = { Icon(painterResource(R.drawable.nola_settings), null, Modifier.size(18.dp)) }, onClick = onParams)
            if (onTest != null) menuItem(R.string.models_inference_test, icon = { Icon(painterResource(R.drawable.nola_execution), null, Modifier.size(18.dp)) }, onClick = onTest)
            if (onCapabilities != null) menuItem(R.string.models_execution_capabilities, icon = { Icon(NolaIcons.Shield, null, Modifier.size(18.dp)) }, onClick = onCapabilities)
            if (onDeleteLocal != null) {
                val tint = MaterialTheme.colorScheme.error.copy(alpha = if (!isRunning) 1f else 0.38f)
                menuItem(R.string.common_delete, enabled = !isRunning, destructive = true,
                    icon = { Icon(NolaIcons.Trash, null, tint = tint, modifier = Modifier.size(18.dp)) }, onClick = { haptics.warning(); onDeleteLocal() })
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
            NolaTextField(
                value = prompt, onValueChange = onPromptChange, label = { Text(stringResource(R.string.models_inference_test_prompt)) }, modifier = Modifier.fillMaxWidth(), minLines = 3, enabled = !running,
            )
            NolaActionButton(onClick = if (running) onStop else onRun, enabled = running || prompt.isNotBlank(), destructive = running, modifier = Modifier.heightIn(min = 46.dp)) {
                Text(stringResource(if (running) R.string.models_stop else R.string.models_inference_test_run))
            }
            if (running || output.isNotBlank()) {
                val phase = CorePresentationPolicy.replyActivity(
                    live = running && error == null, input = false, executing = false, answer = output.isNotBlank(),
                    thinking = false, history = output.isNotBlank(),
                )
                ReplyActivityLine(if (phase == CorePresentationPolicy.ReplyActivity.Waiting) pendingReplyLabel()
                    else ReplyActivityLabel(stringResource(R.string.models_inference_test_output)))
                if (output.isNotBlank()) {
                    SmoothStreamingMarkdownRenderer(text = output, isStreaming = running,
                        modifier = rememberReplyEntrance(visible = true, live = running, owner = model.id))
                }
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
            Spacer(Modifier.height(NolaSpacing.lg))
        }
    }
}

@Composable
private fun EndpointConfigSheet(
    loadPresets: suspend () -> List<ModelProviderPreset>,
    currentEndpoint: String, currentApiKey: String, currentModel: String, currentWireProtocol: ModelWireProtocol,
    onSave: (EndpointConfigDraft) -> Unit, onDismiss: () -> Unit,
    saving: Boolean = false, error: String? = null, onClearError: () -> Unit,
) {
    var editorDirty by remember { mutableStateOf(false) }
    GuardedEditorSheet(busy = saving, dirty = editorDirty, onDismiss = onDismiss) { requestDismiss ->
        Column(
            Modifier.fillMaxWidth().imePadding().navigationBarsPadding()
                .padding(horizontal = NolaSpacing.xl).padding(bottom = NolaSpacing.lg),
            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.models_endpoint_sheet_title), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                IconButton(onClick = requestDismiss, enabled = !saving) {
                    Icon(NolaIcons.Close, stringResource(R.string.common_close))
                }
            }
            // Only the fields scroll. Resizing for the IME must not move Save
            // into the scrolling content or behind the navigation bar.
            EndpointConfigFields(
                currentEndpoint, currentApiKey, currentModel, currentWireProtocol, saving, error, onSave, loadPresets,
                onDirtyChange = { editorDirty = it }, onClearError = onClearError,
                fieldsModifier = Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
            )
        }
    }
}

internal class EndpointConfigDraft(endpoint: String, key: String, model: String, protocol: ModelWireProtocol) {
    var endpoint by mutableStateOf(endpoint)
    var key by mutableStateOf(key)
    var model by mutableStateOf(model)
        private set
    var catalog by mutableStateOf<ApiModelCatalog?>(null)
    private var modelFromList = false
    var protocol by mutableStateOf(protocol)
    val hasChanges: Boolean
        get() = endpoint.isNotEmpty() || key.isNotEmpty() || model.isNotEmpty() || protocol != ModelWireProtocol.ChatCompletions

    fun setModelID(value: String, fromList: Boolean = false) {
        model = value
        modelFromList = fromList
    }

    fun clearSuggestedModel() {
        if (modelFromList) setModelID("")
    }

    fun reset() {
        catalog = null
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

private fun discoverRemoteModels(endpoint: String, apiKey: String, protocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions, invalidEndpointMessage: String): ApiModelCatalog {
    val base = endpoint.trim().trimEnd('/')
    require(RemoteModelEndpointURL.isValid(base)) { invalidEndpointMessage }
    return discoverRemoteModelsViaCore(base, apiKey, protocol)
}

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun EndpointConfigFields(
    initialEndpoint: String, initialApiKey: String, initialModel: String, initialWireProtocol: ModelWireProtocol,
    saving: Boolean, error: String?, onSave: (EndpointConfigDraft) -> Unit,
    loadPresets: suspend () -> List<ModelProviderPreset>,
    onClearError: () -> Unit, onDirtyChange: (Boolean) -> Unit = {},
    draft: EndpointConfigDraft = remember { EndpointConfigDraft(initialEndpoint, initialApiKey, initialModel, initialWireProtocol) },
    fieldsModifier: Modifier = Modifier,
) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var showApiKey by remember(draft) { mutableStateOf(false) }
    var keyCleared by remember(draft) { mutableStateOf(false) }
    var showAdvanced by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    var discovering by remember { mutableStateOf(false) }
    val discoveredModels = remember(draft.catalog) { draft.catalog?.models?.keys?.toList().orEmpty() }
    val selectedIds = remember(draft.model) { parseModelNames(draft.model) }
    var choicesExpanded by remember(draft.endpoint, draft.protocol) { mutableStateOf(selectedIds.isEmpty()) }
    var addingModels by remember(draft.endpoint, draft.protocol) { mutableStateOf(false) }
    val multiple = addingModels || (choicesExpanded && selectedIds.size > 1)
    var discoveryError by remember { mutableStateOf<String?>(null) }
    var discoveryJob by remember { mutableStateOf<Job?>(null) }
    val endpointInvalid = draft.endpoint.isNotBlank() && !RemoteModelEndpointURL.isValid(draft.endpoint)
    fun invalidateDiscovery() {
        discoveryJob?.cancel()
        discoveryJob = null
        discovering = false
        draft.catalog = null
        discoveryError = null
        addingModels = false
    }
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
    var observingDraft by remember(draft) { mutableStateOf(false) }
    LaunchedEffect(draft.endpoint, draft.key, draft.model, draft.protocol) {
        if (observingDraft && error != null) onClearError()
        observingDraft = true
        onDirtyChange(draft.endpoint != initialEndpoint || draft.key != initialApiKey || draft.model != initialModel || draft.protocol != initialWireProtocol)
    }
    @Composable
    fun SetupStepHeader(number: Int, title: String) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(
                Modifier.size(22.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primary),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    "$number",
                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                    color = MaterialTheme.colorScheme.onPrimary,
                )
            }
            Text(
                title,
                style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                color = MaterialTheme.colorScheme.onSurface,
            )
        }
    }
    Column(fieldsModifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        SetupStepHeader(1, stringResource(R.string.models_provider_presets))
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
                    shape = RoundedCornerShape(NolaRadius.md),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
                    border = BorderStroke(1.dp, NolaColors.hairlineBorder),
                    modifier = Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).testTag("model.setup.presets"),
                ) {
                    Text(stringResource(R.string.models_provider_presets), Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurface)
                    if (presets.isEmpty()) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    else Text(selectedPreset?.title ?: stringResource(R.string.models_provider_custom))
                    Icon(NolaIcons.ChevronDown, contentDescription = null)
                }
                NolaMenu(expanded = showProviders, onDismissRequest = { showProviders = false }, modifier = Modifier.heightIn(max = 384.dp)) {
                    presets.forEach { preset ->
                        val selected = preset.id == (selectedPreset?.id ?: "custom")
                        DropdownMenuItem(
                            text = { Text(if (preset.id == "custom") stringResource(R.string.models_provider_custom) else preset.title) },
                            trailingIcon = { if (selected) Icon(NolaIcons.Check, contentDescription = null) },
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
            NolaTextField(
                draft.endpoint, ::changeEndpoint, label = { Text(stringResource(R.string.models_base_url)) }, placeholder = { Text("https://api.example.com/v1") }, colors = fieldColors, singleLine = true, enabled = !saving, isError = endpointInvalid,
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
            Spacer(Modifier.height(4.dp))
            SetupStepHeader(2, stringResource(R.string.models_api_key))
            NolaTextField(
                draft.key, {
                    if (draft.key != it) invalidateDiscovery()
                    keyCleared = false
                    draft.key = it
                }, label = { Text(stringResource(R.string.models_api_key)) }, colors = fieldColors, singleLine = true, enabled = !saving,
                visualTransformation = if (showApiKey) VisualTransformation.None else PasswordVisualTransformation(),
                trailingIcon = { SecretVisibilityToggle(showApiKey, !saving) { showApiKey = !showApiKey } },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { focusManager.moveFocus(FocusDirection.Next) }),
                modifier = Modifier.fillMaxWidth().testTag("model.setup.key"),
            )
        }
        SetupStepHeader(3, stringResource(R.string.models_setup_pick_model))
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
                            if (found.models.isEmpty()) {
                                discoveryError = discoverEmptyMsg
                            } else {
                                draft.catalog = found
                                keyCleared = false
                                choicesExpanded = true
                            }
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
                if (discovering) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Icon(NolaIcons.Search, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(if (discoveredModels.isEmpty()) R.string.models_discover else R.string.models_chatgpt_refresh))
            }
            if (discovering) {
                TextButton(onClick = { discoveryJob?.cancel() }) { Text(stringResource(R.string.common_cancel)) }
            } else if (addingModels || (discoveredModels.isNotEmpty() && selectedIds.isNotEmpty())) {
                TextButton(
                    enabled = !saving,
                    onClick = {
                        addingModels = !multiple
                        choicesExpanded = addingModels
                    },
                ) { Text(stringResource(if (multiple) R.string.common_done else R.string.chat_add_model_cta)) }
            }
        }
        discoveryError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
        val modelChoices = discoveredModels.ifEmpty { selectedPreset?.suggestedModels.orEmpty() }
        if (modelChoices.isNotEmpty()) {
            NolaDisclosureBar(
                title = stringResource(if (discoveredModels.isEmpty()) R.string.models_suggested_choices else R.string.models_discovered_choose),
                expanded = choicesExpanded, onToggle = {
                    choicesExpanded = !choicesExpanded
                    if (!choicesExpanded) addingModels = false
                },
                enabled = !saving && !discovering, modifier = Modifier.testTag("model.setup.choices"),
            )
            if (choicesExpanded) {
                ApiModelChoices(modelChoices, selectedIds, multiple, enabled = !saving && !discovering) { id ->
                    focusManager.clearFocus()
                    keyboard?.hide()
                    if (multiple) {
                        // Keep the first selection as the default when adding more models.
                        val next = if (id in selectedIds) selectedIds - id else selectedIds + id
                        draft.setModelID(next.joinToString(", "), fromList = true)
                        addingModels = true
                    } else {
                        draft.setModelID(id, fromList = true)
                        choicesExpanded = false
                    }
                }
            }
        }
        NolaTextField(
            draft.model, { draft.setModelID(it) }, label = { Text(stringResource(R.string.models_default_model_id)) }, colors = fieldColors, singleLine = true, enabled = !saving,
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
        Text(stringResource(R.string.models_manual_setup_summary), style = MaterialTheme.typography.bodyMedium)
    }
    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    NolaActionButton(
        onClick = { focusManager.clearFocus(); keyboard?.hide(); onSave(draft) },
        enabled = !saving && !discovering && !needsKey && RemoteModelEndpointURL.isValid(draft.endpoint) && draft.model.isNotBlank(),
        modifier = Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).testTag("model.setup.save"),
    ) {
        if (saving) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
        else Text(stringResource(R.string.models_save_and_use))
    }
}

@Composable
private fun ApiModelChoices(
    models: List<String>, selected: List<String>, multiple: Boolean, enabled: Boolean, onChoose: (String) -> Unit,
) {
    var search by remember(models) { mutableStateOf("") }
    val focus = LocalFocusManager.current
    if (models.size > 5) {
        NolaListSearch(
            value = search, placeholder = stringResource(R.string.common_search),
            onValueChange = { search = it }, onSearch = { focus.clearFocus() }, onClear = { search = "" },
            modifier = Modifier.testTag("model.setup.search"),
        )
    }
    // Pin the current selection on opening, without moving rows under a multi-select tap.
    val ordered = remember(models) { selected.filter { it in models } + models.filterNot { it in selected } }
    val query = search.trim()
    val matches = remember(ordered, query) {
        if (query.isEmpty()) ordered else ordered.filter { it.contains(query, ignoreCase = true) }
    }
    if (matches.isEmpty()) {
        Text(stringResource(R.string.chat_no_search_results), style = MaterialTheme.typography.bodyMedium)
    } else key(query, models) {
        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 240.dp)) {
            items(matches, key = { it }) { id ->
                val checked = id in selected
                if (multiple) {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm))
                            .toggleable(checked, enabled, Role.Checkbox) { onChoose(id) }
                            .heightIn(min = 48.dp).padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(checked, null, enabled = enabled, colors = nolaCheckboxColors())
                        Text(id, Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
                    }
                } else {
                    NolaRadioOption(id, checked, enabled) { onChoose(id) }
                }
            }
        }
    }
}

@Composable
internal fun HostPairingSheet(
    onDismiss: () -> Unit, onVerified: (String) -> Unit = { onDismiss() },
    initialUrl: String? = null, initialHostId: String? = null, viewModel: ModelsViewModel = hiltViewModel(),
    selectAsDefault: Boolean = true,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    // Only an explicit edit can reuse a credential. A new pairing always starts empty.
    val editCurrent = initialHostId == null && !initialUrl.isNullOrBlank() && initialUrl == state.webHostUrl
    WebHostConfigSheet(
        currentUrl = initialUrl.orEmpty(),
        currentToken = if (editCurrent) state.webHostToken else "",
        currentCertificateSha256 = if (editCurrent) state.webHostCertificateSha256 else "",
        initialImportedHostId = initialHostId, onSave = { url, token, pin, identity, committing, completed ->
            viewModel.saveWebHostConfig(url, token, pin, identity, committing, completed, selectAsDefault)
        },
        onCancelConnection = viewModel::cancelWebHostConnection, onVerified = onVerified, onDismiss = onDismiss,
        selectAsDefault = selectAsDefault,
        lanDiscoverySearching = state.lanDiscoverySearching,
        discoveredLanHosts = state.discoveredLanHosts,
        onToggleLanDiscovery = viewModel::toggleLanDiscovery,
        onStopLanDiscovery = viewModel::stopLanDiscovery,
    )
}

@Composable
fun WebHostConfigSheet(
    currentUrl: String, currentToken: String, currentCertificateSha256: String,
    onSave: (String, String, String, String?, () -> Unit, (Boolean, String) -> Unit) -> Unit, onDismiss: () -> Unit,
    onCancelConnection: () -> Unit = {}, onVerified: (String) -> Unit = { onDismiss() }, initialImportedHostId: String? = null,
    selectAsDefault: Boolean = true,
    lanDiscoverySearching: Boolean = false,
    discoveredLanHosts: List<com.nola.data.remote.DiscoveredLanHost> = emptyList(),
    onToggleLanDiscovery: (() -> Unit)? = null,
    onStopLanDiscovery: (() -> Unit)? = null,
) {
    // A pasted URL can be a complete relay invitation. Keep credentials out of saved instance state.
    val initialDirectUrl = currentUrl.takeUnless(::isRelayLogicalOrigin).orEmpty()
    var url by remember { mutableStateOf(initialDirectUrl) }
    var token by remember { mutableStateOf("") }
    var certificateSha256 by remember { mutableStateOf(if (initialDirectUrl.isNotEmpty()) currentCertificateSha256 else "") }
    var invitation by remember { mutableStateOf<MobileInvitation.Ready?>(null) }
    var readingPhoto by remember { mutableStateOf(false) }
    var isConnecting by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    var connectionGeneration by remember { mutableIntStateOf(0) }
    var inlineError by remember { mutableStateOf<String?>(null) }
    var importedSetupOrigin by remember { mutableStateOf(initialImportedHostId?.let { initialDirectUrl }) }
    var importedSetupHostId by remember { mutableStateOf(initialImportedHostId) }
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val isRelayLink = invitation != null
    val editing = !readingPhoto && !isConnecting
    val showCertificate = !isRelayLink && !isRelayLogicalOrigin(url) && (certificateSha256.isNotBlank() || Uri.parse(url.trim()).scheme.equals("https", ignoreCase = true))
    val dirty = url != initialDirectUrl || token.isNotBlank() || certificateSha256 != (if (initialDirectUrl.isNotEmpty()) currentCertificateSha256 else "")
    val canUseSavedToken = initialDirectUrl.isNotEmpty() && currentToken.isNotBlank() && sameWebHostDestination(initialDirectUrl, url)
    val showManual = !isRelayLink
    val mobileStrings = rememberConnectionStrings("share.mobile")

    LifecycleResumeEffect(onStopLanDiscovery) {
        onPauseOrDispose { onStopLanDiscovery?.invoke() }
    }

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
                onStopLanDiscovery?.invoke()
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
            Text(stringResource(R.string.chat_setup_host), Modifier.testTag("models.host.heading"), style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(NolaSpacing.lg))
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())
                    .animateContentSize(nolaTween(NolaMotion.disclosure)).testTag("models.host.fields"),
                verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
            ) {
                Text(stringResource(if (selectAsDefault) R.string.models_host_direction else R.string.handoff_directory_hint),
                    style = MaterialTheme.typography.bodyMedium)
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
                } else {
                    // Peer Card 1: Cross-network Encrypted Relay (QR / Photo / Paste link)
                    ConnectionGroup(Modifier.testTag("models.host.sheet.peer.relay")) {
                        Column(Modifier.fillMaxWidth().padding(NolaSpacing.lg), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                            PeerConnectionCardHeader(
                                icon = NolaIcons.Shield,
                                title = mobileStrings("relayTitle"),
                                badge = mobileStrings("relayBadge"),
                                description = mobileStrings("relayDesc"),
                                accentColor = MaterialTheme.colorScheme.primary,
                            )
                            HostQrActions(
                                enabled = editing,
                                onReading = { readingPhoto = it },
                                onCode = { importPairing(it, allowSetup = false) },
                                onError = { inlineError = context.getString(it) },
                            )
                            if (readingPhoto) LinearProgressIndicator(Modifier.fillMaxWidth())
                            TextButton(
                                modifier = Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact).testTag("models.host.paste"),
                                enabled = editing,
                                onClick = {
                                    val text = runCatching { clipboard.getText()?.text }.getOrNull()
                                    importPairing(text.orEmpty(), allowSetup = true)
                                },
                            ) {
                                Icon(NolaIcons.Clipboard, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(stringResource(R.string.models_web_host_paste_setup), textAlign = TextAlign.Center)
                            }
                        }
                    }

                    // Peer Card 2: Same-Wi-Fi Direct LAN (Expanded by default — Bonjour/NSD discovery + direct fields)
                    ConnectionGroup(Modifier.testTag("models.host.sheet.peer.lan")) {
                        Column(Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.lg, top = NolaSpacing.lg, bottom = NolaSpacing.xs)) {
                            PeerConnectionCardHeader(
                                icon = NolaIcons.Wifi,
                                title = mobileStrings("lanPeerTitle"),
                                badge = mobileStrings("lanPeerBadge"),
                                description = mobileStrings("lanPeerDesc"),
                                accentColor = NolaColors.success,
                            )
                        }
                        if (onToggleLanDiscovery != null) {
                            LanDiscoveryRows(
                                searching = lanDiscoverySearching,
                                discoveredHosts = discoveredLanHosts,
                                onToggleScan = onToggleLanDiscovery,
                                onPairDiscovered = { host ->
                                    onStopLanDiscovery?.invoke()
                                    url = host.origin
                                    importedSetupOrigin = host.origin
                                    importedSetupHostId = host.hostId
                                    token = ""
                                    certificateSha256 = ""
                                    inlineError = null
                                    tokenFocus.requestFocus()
                                },
                                enabled = editing,
                                tagPrefix = "models.host.sheet",
                            )
                        }
                        Column(
                            Modifier.fillMaxWidth().padding(start = NolaSpacing.lg, end = NolaSpacing.lg, top = NolaSpacing.sm, bottom = NolaSpacing.lg),
                            verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
                        ) {
                            NolaTextField(
                                value = url, enabled = editing, singleLine = true,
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
                            NolaTextField(
                                value = token, enabled = editing, singleLine = true,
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
                            if (showCertificate) {
                                NolaDisclosureBar(stringResource(R.string.models_advanced_tls), expanded = showAdvancedTls,
                                    onToggle = { showAdvancedTls = !showAdvancedTls }, modifier = Modifier.testTag("models.host.advancedTls"), enabled = editing)
                                AnimatedVisibility(visible = showAdvancedTls, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                                    NolaTextField(
                                        value = certificateSha256, enabled = editing, singleLine = true,
                                        onValueChange = {
                                            if ('#' in it || it.trimStart().startsWith("{")) {
                                                importPairing(it, allowSetup = true)
                                                return@NolaTextField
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
                        }
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth().padding(vertical = NolaSpacing.xs),
                    horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm), verticalAlignment = Alignment.Top,
                ) {
                    Icon(NolaIcons.Shield, null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                    Text(stringResource(R.string.models_web_host_trust_explanation), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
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
                NolaActionButton(onClick = ::submit, enabled = canSubmit, modifier = btnMod.heightIn(min = NolaSize.rowCompact).testTag("models.host.verify")) {
                    if (isConnecting) { CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current); Spacer(Modifier.width(6.dp)) }
                    Text(stringResource(actionRes), textAlign = TextAlign.Center)
                }
            }
            val cancelBtn: @Composable (Modifier) -> Unit = { btnMod ->
                TextButton(onClick = onCancelClick, enabled = !saving, modifier = btnMod) { Text(cancelLabel, textAlign = TextAlign.Center) }
            }
            Column(Modifier.fillMaxWidth().padding(top = NolaSpacing.sm)) {
                AnimatedVisibility(
                    visible = showManual || isRelayLink, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit(),
                ) { primaryBtn(Modifier.fillMaxWidth()) }
                cancelBtn(Modifier.fillMaxWidth().heightIn(min = NolaSize.rowCompact))
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChatGptAccountSection(
    status: AndroidApplicationRuntime.ChatGptPlanStatus?, busy: Boolean, error: String?, selectedModelId: String?,
    onSignIn: () -> Unit, onReopenUrl: (String) -> Unit, onCancel: () -> Unit, onRefresh: () -> Unit, onSignOut: () -> Unit,
    onSelectModel: (String, String) -> Unit,
    modelActions: @Composable (String) -> Unit,
) {
    val stateName = status?.state.orEmpty()
    val loading = status == null && error.isNullOrBlank()
    val signIn = !loading && stateName != "pending" && stateName != "connected"
    Column(Modifier.fillMaxWidth()) {
        val action = if (signIn) Modifier.testTag("models.chatgpt.sign_in")
            .clickable(role = Role.Button, enabled = !busy, onClick = onSignIn) else Modifier
        NolaSetupRow(
            icon = NolaIcons.Person,
            title = if (signIn) stringResource(R.string.models_chatgpt_sign_in_button) else "ChatGPT",
            detail = when (stateName) {
                "pending" -> stringResource(R.string.models_chatgpt_pending)
                "connected" -> status?.account
                else -> stringResource(R.string.models_chatgpt_subtitle)
            },
            modifier = action,
        ) {
            when {
                loading || busy || stateName == "pending" -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                stateName == "connected" -> Icon(NolaIcons.CheckCircle, null, Modifier.size(18.dp), tint = NolaColors.success)
                signIn -> NolaPageChevron()
            }
        }
        if (!error.isNullOrBlank()) Text(error, Modifier.padding(start = NolaSpacing.lg, end = NolaSpacing.lg, bottom = NolaSpacing.md),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
        when (stateName) {
            "pending" -> FlowRow(
                Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.md),
                horizontalArrangement = Arrangement.spacedBy(NolaSpacing.sm),
            ) {
                status?.authorizationUrl?.let { url ->
                    OutlinedButton(enabled = !busy, onClick = { onReopenUrl(url) }) {
                        Text(stringResource(R.string.models_chatgpt_reopen))
                    }
                }
                TextButton(enabled = !busy, onClick = onCancel) { Text(stringResource(R.string.common_cancel)) }
            }
            "connected" -> {
                var showPlanModels by rememberSaveable { mutableStateOf(false) }
                var previousState by rememberSaveable { mutableStateOf(stateName) }
                LaunchedEffect(stateName) {
                    if (previousState == "pending" && stateName == "connected") {
                        showPlanModels = true
                    }
                    previousState = stateName
                }
                val models = status?.models.orEmpty()
                val activeModel = models.firstOrNull { it.id == selectedModelId }
                Column(
                    Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg).padding(bottom = NolaSpacing.md),
                    verticalArrangement = Arrangement.spacedBy(NolaSpacing.md),
                ) {
                    val toggleShape = RoundedCornerShape(NolaRadius.md)
                    Row(
                        modifier = Modifier.fillMaxWidth().clip(toggleShape)
                            .background(NolaColors.rowFill, toggleShape)
                            .clickable(
                                role = Role.Button,
                                onClickLabel = stringResource(if (showPlanModels) R.string.common_collapse else R.string.common_expand),
                            ) { showPlanModels = !showPlanModels }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 12.dp, vertical = 8.dp)
                            .testTag("models.chatgpt.models.toggle"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            stringResource(R.string.models_chatgpt_models_count, models.size),
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        if (activeModel != null && !showPlanModels) {
                            NolaBadge(
                                text = activeModel.name,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                        }
                        Spacer(Modifier.weight(1f))
                        NolaDisclosureChevron(expanded = showPlanModels)
                    }
                    AnimatedVisibility(visible = showPlanModels, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
                        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(NolaSpacing.md)) {
                            if (models.isNotEmpty()) {
                                Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    models.forEach { item ->
                                        val isCurrent = selectedModelId == item.id
                                        val shape = RoundedCornerShape(NolaRadius.md)
                                        Row(
                                            modifier = Modifier.fillMaxWidth().clip(shape)
                                                .background(if (isCurrent) NolaColors.segmentTrack else NolaColors.rowFill, shape)
                                                .selectable(selected = isCurrent, role = Role.RadioButton, enabled = !busy) {
                                                    onSelectModel(item.id, item.name)
                                                }
                                                .heightIn(min = 48.dp).padding(start = 12.dp, end = if (isCurrent) 0.dp else 12.dp),
                                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
                                        ) {
                                            Text(item.name, style = MaterialTheme.typography.bodyMedium.copy(fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Medium),
                                                color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                            if (isCurrent) Icon(NolaIcons.Check, null, tint = MaterialTheme.colorScheme.onSurface, modifier = Modifier.size(18.dp))
                                            else Text(stringResource(R.string.models_chatgpt_use), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = MaterialTheme.colorScheme.onSurface)
                                            modelActions(item.id)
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
                    }
                }
            }
            else -> Unit
        }
    }
}

@Composable
private fun SecretVisibilityToggle(visible: Boolean, enabled: Boolean, onToggle: () -> Unit) {
    IconButton(onClick = onToggle, enabled = enabled) {
        Icon(if (visible) NolaIcons.EyeOff else NolaIcons.Eye, stringResource(if (visible) R.string.models_hide_secret else R.string.models_show_secret))
    }
}

@Composable
private fun wireProtocolLabel(protocol: ModelWireProtocol): String = when (protocol) {
    ModelWireProtocol.Responses -> stringResource(R.string.models_protocol_responses)
    ModelWireProtocol.Anthropic -> "Anthropic Messages"
    ModelWireProtocol.Gemini -> "Google Gemini"
    ModelWireProtocol.ChatCompletions -> stringResource(R.string.models_protocol_chat_completions)
}
