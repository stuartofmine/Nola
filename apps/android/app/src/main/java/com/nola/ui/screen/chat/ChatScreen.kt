@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.nola.ui.screen.chat

import com.nola.ui.adaptive.LocalFoldableWindowState
import com.nola.ui.adaptive.NolaTwoPanes
import com.nola.ui.components.NolaMenu
import com.nola.ui.components.NolaReplyMotion
import com.nola.ui.components.closesGently
import com.nola.ui.components.NolaTextField
import com.nola.data.local.OnCoreChange
import com.nola.data.local.QueuedMessageItem
import com.nola.ui.theme.NolaConcepts
import com.nola.ui.theme.NolaIcons
import com.nola.ui.theme.toComposeFontFamily

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.PredictiveBackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.rememberTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.movableContentOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.foundation.selection.selectable
import com.nola.ui.components.NolaGroupDivider
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.PointerEventPass
import com.nola.ui.components.nolaGroupItem
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.nola.R
import com.nola.core.AgentCoreTaskGuidanceQueue
import com.nola.core.AgentCoreTaskHandle
import com.nola.core.AgentCoreTaskKind
import com.nola.core.AgentCoreTaskState
import com.nola.core.AndroidAgentPermissionAction
import com.nola.core.IntelligenceEvent
import com.nola.core.IntelligenceIngestRequest
import com.nola.core.IntelligenceMemoryCandidate
import com.nola.core.IntelligenceTaskOutcome
import com.nola.core.PersonalIntelligenceCore
import com.nola.data.health.AndroidHealthDataSource
import com.nola.domain.model.AnswerSource
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.decodeAgentThinkingFromMeta
import com.nola.domain.model.decodeAnswerSourcesFromMeta
import com.nola.domain.model.decodeHostToolEventsFromMeta
import com.nola.domain.projection.CompactionSourceNavigator
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.ui.components.HostToolCard
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDialogTokens
import com.nola.ui.components.NolaEmptyState
import com.nola.ui.components.NolaIconButton
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.NolaSetupRow
import com.nola.ui.components.NolaSwitch
import com.nola.ui.components.PermissionDialog
import com.nola.ui.components.ReplyActivityLabel
import com.nola.ui.components.LocalReplyViewportHeight
import com.nola.ui.components.ReplyActivityLine
import com.nola.ui.components.SmoothStreamingMarkdownRenderer
import com.nola.ui.components.rememberReplyEntrance
import com.nola.ui.components.ThinkingBlock
import com.nola.ui.components.dismissImeOnBlankTap
import com.nola.ui.components.externalAgentAccent
import com.nola.ui.components.hostToolDisplayName
import com.nola.ui.components.hostToolStatusStringRes
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.nolaFlatButtonElevation
import com.nola.ui.components.nolaPageGutter
import com.nola.ui.components.nolaPrimaryButtonBorder
import com.nola.ui.components.nolaPrimaryButtonColors
import com.nola.ui.components.nolaTactilePress
import com.nola.ui.components.rememberNolaHaptics
import com.nola.ui.components.rememberPermissionStrings
import com.nola.ui.screen.intelligence.IntelligenceEntryKind
import com.nola.ui.screen.intelligence.IntelligenceViewModel
import com.nola.ui.screen.models.HostPairingSheet
import com.nola.util.DiagnosticLog as Log
import java.util.UUID
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.json.JSONObject

const val CHAT_STREAMING_MARKDOWN_TEST_TAG = "chat.streaming.markdown"

@dagger.hilt.EntryPoint
@dagger.hilt.InstallIn(dagger.hilt.components.SingletonComponent::class)
internal interface ChatArtifactHostEntryPoint {
    fun webHostApiService(): com.nola.data.remote.api.WebHostApiService
    fun preferenceDataStore(): com.nola.data.local.datastore.PreferenceDataStore
}
const val CHAT_MESSAGE_TEST_TAG_PREFIX = "chat.message."
const val CHAT_TRANSCRIPT_TAIL_TEST_TAG = "chat.transcript.tail"
val ChatTranscriptMessageIds = androidx.compose.ui.semantics.SemanticsPropertyKey<List<String>>("ChatTranscriptMessageIds")
val ChatStreamingMarkdownSourceKey = SemanticsPropertyKey<String>("ChatStreamingMarkdownSource")
var SemanticsPropertyReceiver.chatStreamingMarkdownSource by ChatStreamingMarkdownSourceKey
val ChatComposerGenerationActiveKey = SemanticsPropertyKey<Boolean>("ChatComposerGenerationActive")
var SemanticsPropertyReceiver.chatComposerGenerationActive by ChatComposerGenerationActiveKey

private data class CommandDisplay(val title: String, val output: String, val expanded: Boolean = false) {
    val isLong = output.length > 128 || output.lineSequence().take(4).count() > 3
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CommandResult(result: CommandDisplay, onExpand: () -> Unit, onDismiss: () -> Unit) {
    val header: @Composable () -> Unit = {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(result.title, style = MaterialTheme.typography.labelLarge, fontFamily = FontFamily.Monospace, modifier = Modifier.weight(1f))
            if (result.output.isNotBlank()) {
                MessageCopyAction(result.output, compact = true)
            }
            if (!result.expanded) {
                IconButton(onClick = onExpand, modifier = Modifier.size(48.dp)) {
                    Icon(NolaIcons.Expand, contentDescription = stringResource(R.string.common_expand), modifier = Modifier.size(18.dp))
                }
            }
            IconButton(onClick = onDismiss, modifier = Modifier.size(48.dp).testTag("chat.command.result.close")) {
                Icon(NolaIcons.Close, stringResource(R.string.common_dismiss))
            }
        }
    }
    if (result.expanded) {
        com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = onDismiss) {
            Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 20.dp)) {
                header()
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).testTag("chat.command.result")) {
                    SelectionContainer {
                        Text(result.output, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(bottom = 20.dp))
                    }
                }
            }
        }
    } else {
        Surface(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            shape = RoundedCornerShape(NolaRadius.md),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
        ) {
            Column(Modifier.padding(horizontal = 12.dp)) {
                header()
                Text(result.output, style = MaterialTheme.typography.bodySmall, maxLines = 3, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(bottom = 10.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ChatScreen(
    viewModel: ChatViewModel = hiltViewModel(),
    intelligenceViewModel: IntelligenceViewModel = hiltViewModel(),
    attachmentImporter: AndroidAttachmentImporter = rememberAndroidAttachmentImporter(),
    onOpenModels: () -> Unit = {},
    onOpenHost: () -> Unit = onOpenModels,
    onOpenPlans: () -> Unit = {},
    onDetailVisibilityChanged: (Boolean) -> Unit = {},
    requestedConversationId: String? = null,
    requestedNewConversation: Boolean = false,
    onRequestedConversationConsumed: () -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val opening by viewModel.conversationOpening.collectAsStateWithLifecycle()
    val isOpeningConversation = opening?.showProgress == true
    val navigationFocusManager = androidx.compose.ui.platform.LocalFocusManager.current
    val navigationKeyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    fun dismissNavigationKeyboard() {
        navigationFocusManager.clearFocus()
        navigationKeyboard?.hide()
    }
    val dualPane = LocalFoldableWindowState.current.isDualPane
    var showConversations by rememberSaveable { mutableStateOf(true) }
    var choosingHostConversation by rememberSaveable(state.conversationId) { mutableStateOf(false) }
    fun setShowConversations(show: Boolean) {
        if (show && !dualPane) viewModel.continuity.leave()
        if (!show) choosingHostConversation = false
        showConversations = show
        onDetailVisibilityChanged(!show && !dualPane)
    }
    LaunchedEffect(requestedConversationId, requestedNewConversation) {
        if (requestedNewConversation) {
            dismissNavigationKeyboard()
            viewModel.newConversation()
            setShowConversations(false)
            onRequestedConversationConsumed()
        } else requestedConversationId?.let { owner ->
            dismissNavigationKeyboard()
            if (viewModel.openFromDirectory(owner)) {
                setShowConversations(false)
            } else if (viewModel.conversationListError.value != null) {
                setShowConversations(true)
            }
            onRequestedConversationConsumed()
        }
    }
    LaunchedEffect(showConversations, dualPane) { onDetailVisibilityChanged(!showConversations && !dualPane) }
    val continuity = viewModel.continuity
    val handoff = rememberConversationLock(
        continuity, state.conversationId, !showConversations || dualPane, state.executionHostBinding != null, viewModel::startedHere,
    )
    val commandLocale = LocalConfiguration.current.locales[0]
    val commandLanguage = remember(commandLocale) { ComposerCommand.localeIndex(commandLocale) }
    // Keep the document launcher registered while the system picker backgrounds this screen.
    val conversationTools = rememberConversationTools(
        continuity, state.conversationId,
        ComposerCommand.locales[commandLanguage],
        (!showConversations || dualPane) && handoff?.blocked == false,
        onOpenConversation = { viewModel.loadConversation(it) },
    )
    // The computer chosen in Connections is independent of the model on this phone
    // and of the execution binding of the currently displayed chat.
    val computerPairing by viewModel.computerPairing.collectAsStateWithLifecycle(initialValue = null)
    val canHandoff = computerPairing?.let { it.displayName != null } ?: state.pairedHostIdentity.isNotBlank()
    val activeGrantHost by viewModel.activeGrantHostId.collectAsStateWithLifecycle(initialValue = "")
    var preferredComputer by remember { mutableStateOf<String?>(null) }
    var showComputerConversations by remember { mutableStateOf(false) }
    var openingComputerChat by remember { mutableStateOf<String?>(null) }
    var connectForHandoff by remember { mutableStateOf(false) }
    var pairedForHandoff by remember { mutableStateOf(false) }
    var inlineHostComputers by remember { mutableStateOf<List<ComputerSource>>(emptyList()) }
    var inlineHostSelectedId by remember { mutableStateOf<String?>(null) }
    var inlineHostDirectory by remember { mutableStateOf<ComputerDirectory?>(null) }
    var inlineHostLoading by remember { mutableStateOf(false) }
    var inlineHostError by remember { mutableStateOf<Int?>(null) }
    var inlineSelection by remember { mutableStateOf<Pair<ComputerDirectory, com.nola.data.remote.api.ComputerConversation>?>(null) }
    var earlierHostPage by remember { mutableStateOf<ComputerDirectory?>(null) }
    var inlineHostRefreshTick by remember { mutableIntStateOf(0) }
    var lastConsumedHostRefreshTick by remember { mutableIntStateOf(0) }
    LaunchedEffect(showConversations, dualPane, canHandoff, computerPairing, inlineHostSelectedId, inlineHostRefreshTick) {
        val earlier = earlierHostPage
        earlierHostPage = null
        if ((!showConversations && !dualPane) || !canHandoff) {
            if (!canHandoff) {
                inlineHostComputers = emptyList()
                inlineHostDirectory = null
                inlineHostError = null
                inlineHostSelectedId = null
            }
            return@LaunchedEffect
        }
        val manualRetry = inlineHostRefreshTick != lastConsumedHostRefreshTick
        lastConsumedHostRefreshTick = inlineHostRefreshTick
        // Wait for any in-flight handoff release to finish so the returned chat does not appear locked.
        if (continuity.releasing.value) {
            continuity.releasing.first { !it }
        }
        inlineHostLoading = true
        inlineHostError = null
        try {
            val computers = continuity.computers()
            ensureActive()
            inlineHostComputers = computers
            val target = if (inlineHostSelectedId == null) computers.firstOrNull()
                else computers.firstOrNull { it.hostId == inlineHostSelectedId }
            if (target == null && inlineHostSelectedId != null) {
                inlineHostDirectory = null
                inlineHostSelectedId = null
                return@LaunchedEffect
            }
            val previous = inlineHostDirectory
            val sameComputer = target != null && previous?.source?.let { source ->
                source.profileId == target.profileId && source.hostId == target.hostId &&
                    source.address == target.address && source.pin == target.pin
            } == true
            if (!sameComputer) inlineHostDirectory = null
            val next = when {
                target == null -> null
                sameComputer && earlier != null && earlier === previous ->
                    continuity.directory(earlier.source, earlierThan = earlier)
                else -> continuity.directory(target, retry = manualRetry)
            }
            ensureActive()
            inlineHostDirectory = next
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            ensureActive()
            inlineHostError = error.directoryError()
            if (inlineHostError == R.string.handoff_source_changed) inlineHostDirectory = null
        } finally {
            inlineHostLoading = false
        }
    }
    val releasing by continuity.releasing.collectAsStateWithLifecycle()
    val releaseFailed by continuity.releaseFailed.collectAsStateWithLifecycle()
    var returningChat by remember { mutableStateOf(false) }
    var returned by remember { mutableStateOf(false) }
    LaunchedEffect(returningChat) {
        if (returningChat) {
            continuity.releasing.first { !it }
            returned = !continuity.releaseFailed.value && showConversations
            returningChat = false
        }
    }
    LaunchedEffect(returned, showConversations, showComputerConversations, connectForHandoff) {
        if (returned) {
            if (showConversations && !showComputerConversations && !connectForHandoff) kotlinx.coroutines.delay(2500)
            returned = false
        }
    }
    fun returnToDirectory() {
        dismissNavigationKeyboard()
        setShowConversations(true)
        viewModel.loadConversations()
    }
    fun returnFromHandoff() {
        dismissNavigationKeyboard()
        // Explicit "Return to computer" must always release the handoff lease, including in dualPane.
        viewModel.continuity.leave()
        setShowConversations(true)
        viewModel.loadConversations()
    }
    fun chooseComputerConversation() {
        dismissNavigationKeyboard()
        inlineSelection = null
        preferredComputer = null
        if (canHandoff) showComputerConversations = true else connectForHandoff = true
    }
    LaunchedEffect(pairedForHandoff) {
        if (pairedForHandoff) {
            // Let the pairing sheet and its focused text fields detach before
            // attaching a second modal window and its scrollable directory.
            androidx.compose.runtime.withFrameNanos { }
            preferredComputer = null
            showComputerConversations = true
            pairedForHandoff = false
        }
    }
    if (connectForHandoff) {
        HostPairingSheet(
            selectAsDefault = false,
            onDismiss = { connectForHandoff = false },
            onVerified = {
                connectForHandoff = false
                viewModel.loadAvailableModels()
                pairedForHandoff = true
            },
        )
    }
    if (showComputerConversations) {
        fun dismissComputerPicker() {
            openingComputerChat?.let { owner ->
                continuity.leave(owner)
                if (viewModel.uiState.value.conversationId == owner) returnToDirectory()
            }
            openingComputerChat = null
            inlineSelection = null
            showComputerConversations = false
        }
        ComputerConversationPicker(
            viewModel, dismiss = ::dismissComputerPicker,
            connect = { dismissComputerPicker(); connectForHandoff = true },
            manage = { dismissComputerPicker(); onOpenHost() },
            preferredHost = preferredComputer,
            opening = openingComputerChat != null,
            initialSelection = inlineSelection,
        ) { owner ->
            // The bookmark is committed. Enter the detail behind the sheet so
            // the normal lock observer can verify the lease and load history.
            openingComputerChat = owner
            setShowConversations(false)
        }
    }

    val editDraft by viewModel.messageEditDraft.collectAsStateWithLifecycle()
    val availableExperts by viewModel.conversationAgentDirectory.collectAsStateWithLifecycle()
    editDraft?.let { MessageEditDialog(it, viewModel::updateMessageEditText,
        viewModel::submitMessageEdit, viewModel::cancelMessageEdit, availableExperts?.agents.orEmpty(),
        viewModel::prepareExpertPicker, viewModel::inlineMentionCandidate) }

    val expertReplyProjections by viewModel.conversationExpertReplies.collectAsStateWithLifecycle()
    val expertColors = remember(availableExperts) { availableExperts?.agents.orEmpty().associate { it.id to it.color } }
    val expertReplies = remember(state.conversationId, expertReplyProjections) {
        expertReplyProjections.filterKeys { it.conversationId == state.conversationId }.mapKeys { it.key.messageId }
    }
    var uiSurfaces by remember(state.conversationId, state.executionHostBinding) {
        mutableStateOf<List<com.nola.data.local.UiSnapshot>>(emptyList())
    }
    var uiSurfaceFailure by remember(state.conversationId, state.executionHostBinding) { mutableStateOf<String?>(null) }
    var uiReadSequence by remember(state.conversationId, state.executionHostBinding) { mutableIntStateOf(0) }
    val hasForeignExpertMessage = remember(expertReplies) {
        expertReplies.values.flatten().any { reply ->
            reply.message?.conversationId?.let { it != reply.participant.contextConversationId } == true
        }
    }
    val surfaceMessages = remember(state.messages, expertReplies) {
        state.messages + expertReplies.values.flatten().mapNotNull { reply ->
            reply.message?.takeIf { it.conversationId == reply.participant.contextConversationId }
        }
    }
    val uiBoundary = remember(surfaceMessages) {
        surfaceMessages.flatMap { message ->
            message.canonicalParts
                .filterIsInstance<com.nola.domain.projection.ConversationProjectionV1.Part.UiSurface>()
                .map { Triple(it.partId, it.revision, it.surface) }
        }
    }
    LaunchedEffect(state.conversationId, state.executionHostBinding, uiBoundary) {
        val conversationId = state.conversationId ?: return@LaunchedEffect
        // The ViewModel resolves the persisted conversation Host for remote surfaces.
        try {
            val sequence = ++uiReadSequence
            val references = surfaceMessages.flatMap { it.canonicalParts }
                .filterIsInstance<com.nola.domain.projection.ConversationProjectionV1.Part.UiSurface>()
                .map { it.surface.identity }.distinct()
            val loaded = references.mapNotNull { identity ->
                viewModel.loadUiSurfaceChanges(identity, uiSurfaces.find { it.identity == identity })
            }
            if (sequence == uiReadSequence) {
                uiSurfaces = loaded
                uiSurfaceFailure = null
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (error: Exception) { uiSurfaceFailure = error.message }
    }
    val composerDrafts = viewModel.composerDrafts
    val composerDraft = composerDrafts.forConversation(state.conversationId)
    // A positive revision is presentation readiness from the canonical load,
    // not an authorization grant. Existing active Runs keep editable drafts.
    // A handoff opens a local bookmark before the first host snapshot arrives.
    // Only that snapshot can confirm an empty chat or a running turn to stop.
    val openingBookmark = handoff?.held == true && opening != null && opening?.id == state.conversationId
    val awaitingHandoffHistory = openingBookmark || (handoff?.held == true && state.executionHostBinding != null &&
        state.v2SessionId.isNullOrBlank() && state.activeTurnId == null && state.messages.isEmpty() &&
        (state.processingState == ProcessingState.Idle || state.processingState == ProcessingState.BuildingContext ||
            state.processingState == ProcessingState.Error))
    val presentationReady = !awaitingHandoffHistory && (state.conversationId == null || state.configurationRevision > 0)
    // It is not known whether this reply still runs on the computer. Stop asks the computer all the same.
    val stopHostRun = state.activeResponseId?.takeIf {
        state.processingState == ProcessingState.AwaitingRecovery && state.currentModel?.source == ModelInfo.ModelSource.WebHost
    }?.let { response -> { viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), response) } }
    val draftWritable = presentationReady && !composerDraft.loading.value && !composerDrafts.initializing.value &&
        composerDraft.persistenceError.value == null
    fun hasCurrentDraftScope(): Boolean {
        val latest = viewModel.uiState.value
        return (latest.conversationId == null || latest.configurationRevision > 0) &&
            latest.executionHostBinding == state.executionHostBinding &&
            composerDrafts.forConversation(latest.conversationId) === composerDraft
    }
    fun canMutateDraft(): Boolean {
        val latest = viewModel.uiState.value
        return hasCurrentDraftScope() && !composerDraft.loading.value && !composerDrafts.initializing.value && composerDraft.persistenceError.value == null
    }
    val composerFocus = remember(composerDraft) { FocusRequester() }
    fun focusComposer() {
        composerFocus.requestFocus()
        navigationKeyboard?.show()
    }
    val retryMessage = if (state.error != null) state.messages.lastOrNull { it.role == ChatRole.user && it.text.isNotEmpty() } else null
    var inputText by composerDraft.text
    val accessOwner = composerDrafts.ownerKey(state.conversationId)
    val pageOwner = composerDrafts.pageKey(state.conversationId)
    var showModelMenu by remember(accessOwner) { mutableStateOf(false) }
    var titleWidth by remember { mutableIntStateOf(0) }
    val modelMenuWidth = 304.dp
    var showAccess by rememberSaveable(accessOwner, state.executionHostBinding, state.currentModel?.source) { mutableStateOf(false) }
    var showIMSearch by rememberSaveable { mutableStateOf(false) }
    var imSearch by rememberSaveable { mutableStateOf("") }
    var pendingScrollToMessageId by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var scrollToBottomNonce by remember(pageOwner) { mutableIntStateOf(0) }
    var showActions by remember { mutableStateOf(false) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameDraft by rememberSaveable { mutableStateOf("") }
    var v2EditTargetId by rememberSaveable(state.conversationId) { mutableStateOf<String?>(null) }
    var v2EditDraft by rememberSaveable(state.conversationId) { mutableStateOf("") }
    val v2EditTarget = v2EditTargetId?.let { id -> state.messages.firstOrNull { it.id == id } }
    var showExecutionBackendMenu by remember { mutableStateOf(false) }
    var pairingHost by rememberSaveable(accessOwner) { mutableStateOf(false) }
    var showHostWorkspaceSheet by rememberSaveable(state.conversationId) { mutableStateOf(false) }
    var hostSheetInitialTab by rememberSaveable(state.conversationId) { mutableIntStateOf(0) }
    var showBotSettingsSheet by rememberSaveable(state.conversationId) { mutableStateOf(false) }
    val directorySnapshot by viewModel.conversationCatalog.collectAsStateWithLifecycle()
    val conversationCatalog = directorySnapshot.orEmpty()
    val activeConversation = remember(conversationCatalog, state.conversationId) {
        conversationCatalog.firstOrNull { it.id == state.conversationId }
    }
    val activeBotConversation = activeConversation?.takeIf { !it.botId.isNullOrBlank() }
    val composerBots by viewModel.composerBots.collectAsStateWithLifecycle()
    val choosingBot by viewModel.choosingBot.collectAsStateWithLifecycle()
    val choiceWords = com.nola.ui.components.rememberModelChoiceStrings()
    val modelStopped = state.stoppedModelName != null && state.conversationId != null && state.currentModel == null
    val stoppedModel = if (modelStopped) state.stoppedModelName + " · " + choiceWords("modelOff") else null
    val hostBot = activeBotConversation?.executionHostBinding != null || state.executionHostBinding != null
    // Opening an inspector is navigation within this conversation. Its panel reloads
    // the authoritative content when the asynchronous Host binding becomes available.
    var inspector by rememberSaveable(state.conversationId) { mutableStateOf<ConversationInspector?>(null) }
    var initialGoalObjective by rememberSaveable(state.conversationId) { mutableStateOf("") }
    val attachmentOwner = ChatViewModel.HostConversationTarget(state)
    var inspectorPreview by remember(attachmentOwner) { mutableStateOf<AndroidInlinePreviewRequest?>(null) }
    val showMoreSettings = inspector == ConversationInspector.Settings
    var showContextSheet by rememberSaveable { mutableStateOf(ContextDisplayMode.Context) }
    var showContextSheetOpen by rememberSaveable(state.conversationId, state.executionHostBinding) { mutableStateOf(false) }
    if (showBotSettingsSheet && !hostBot && activeBotConversation?.botId != null) {
        com.nola.ui.components.AndroidBotSettingsSheet(
            botId = activeBotConversation.botId,
            onSaved = {
                viewModel.loadConversations()
                state.conversationId?.let { viewModel.reloadConversationInBackground(it) }
            },
            onDeleted = {
                showBotSettingsSheet = false
                viewModel.loadConversations()
                setShowConversations(true)
            },
            onDismiss = { showBotSettingsSheet = false },
        )
    }
    var mentionDetails by remember(state.conversationId) { mutableStateOf<InlineExpertMention?>(null) }
    var expertHistoryTarget by remember { mutableStateOf<ExpertHistoryTarget?>(null) }
    expertHistoryTarget?.let { target ->
        androidx.compose.runtime.key(target) { ExpertChildHistoryDialog(target,
            load = { before -> viewModel.loadExpertChildHistory(target, before) },
            onContinue = {
                viewModel.continueExpertChildHistory(target.parentId, target.child)
                inspector = null
                mentionDetails = null
                setShowConversations(false)
            },
            onClose = { expertHistoryTarget = null }) }
    }
    renameTargetId?.let { targetId ->
        NolaAlertDialog(
            modifier = Modifier.imePadding().dismissImeOnBlankTap(),
            onDismissRequest = { renameTargetId = null },
            title = { Text(stringResource(R.string.chat_rename_conversation)) },
            text = {
                NolaTextField(
                    value = renameDraft,
                    onValueChange = { renameDraft = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.chat_conversation_title_hint)) },
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        viewModel.renameConversation(targetId, renameDraft)
                        renameTargetId = null
                    },
                    enabled = renameDraft.trim().isNotEmpty()
                ) {
                    Text(stringResource(R.string.common_save))
                }
            },
            dismissButton = {
                TextButton(onClick = { renameTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            }
        )
    }
    var conversationSearch by rememberSaveable { mutableStateOf("") }
    fun chooseHostConversation() {
        dismissNavigationKeyboard()
        showHostWorkspaceSheet = false
        conversationSearch = ""
        viewModel.loadConversations()
        choosingHostConversation = true
        setShowConversations(true)
    }
    fun returnToHostDraft() {
        dismissNavigationKeyboard()
        setShowConversations(false)
    }
    BackHandler(enabled = showConversations && choosingHostConversation) { returnToHostDraft() }
    val conversationListState = androidx.compose.foundation.lazy.rememberLazyListState()
    val conversationListError by viewModel.conversationListError.collectAsStateWithLifecycle()
    val conversationPreviews by viewModel.conversationPreviews.collectAsStateWithLifecycle()
    val conversationExperts by viewModel.conversationExperts.collectAsStateWithLifecycle()
    val conversationActivity by viewModel.conversationActivity.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val preparingExpertPicker by viewModel.preparingExpertPicker.collectAsStateWithLifecycle()
    mentionDetails?.let { ref ->
        val owner = state.conversationId
        var target by remember(owner, ref) { mutableStateOf<ExpertHistoryTarget?>(null) }
        var description by remember(owner, ref) { mutableStateOf(ref.member?.description.orEmpty()) }
        LaunchedEffect(owner, ref) {
            if (owner != null && ref.member != null) {
                val result = try { viewModel.namedExpertHistory(owner, ref) }
                catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
                catch (_: Exception) { null }
                target = result?.first
                description = result?.second.orEmpty()
            }
        }
        NolaAlertDialog(onDismissRequest = { mentionDetails = null }, title = { Text(ref.label) },
            text = if (description.isBlank()) null else ({ Text(description) }),
            confirmButton = { target?.let { item -> TextButton(onClick = {
                expertHistoryTarget = item
            }) { Text(stringResource(R.string.expert_child_history)) } } },
            dismissButton = { TextButton(onClick = { mentionDetails = null }) { Text(stringResource(R.string.common_done)) } })
    }
    var expertSourceAvailable by remember(state.conversationId) { mutableStateOf(false) }
    var showExpertPicker by rememberSaveable { mutableStateOf(false) }
    var showExpertManagement by rememberSaveable { mutableStateOf(false) }
    val inlineMentions = composerDraft.mentions
    val selectedExpertIds = inlineMentions.map { it.agentId }.toSet()
    val pickerMembers by viewModel.pickerMembers.collectAsStateWithLifecycle()
    var editor by remember(composerDraft) { mutableStateOf(TextFieldValue(inputText, TextRange((composerDraft.caret ?: inputText.length).coerceIn(0, inputText.length)))) }
    val quoteMessage: ((String) -> Unit)? = if (state.expertContextOwner == null && state.taskChildOwner == null) { quotedText ->
        if (canMutateDraft()) {
            val snippet = quotedText.trim().take(240).let { s -> if (quotedText.trim().length > 240) "$s…" else s }
            val blockquote = snippet.lines().joinToString("\n") { "> $it" } + "\n\n"
            val merged = if (composerDraft.text.value.isBlank()) blockquote else "$blockquote${composerDraft.text.value}"
            composerDraft.text.value = merged
            editor = TextFieldValue(merged, TextRange(merged.length))
            composerDraft.caret = editor.selection.end
            focusComposer()
        }
    } else null
    val editorValue = if (editor.text == inputText) editor else TextFieldValue(inputText, TextRange((composerDraft.caret ?: inputText.length).coerceIn(0, inputText.length)))
    fun applyEdit(edit: MentionEdit) {
        editor = edit.value
        composerDraft.caret = edit.value.selection.end
        composerDraft.setContent(edit.value.text, edit.mentions)
    }
    var undoMention by remember(composerDraft) { mutableStateOf<Pair<MentionEdit, MentionEdit>?>(null) }
    var mentionFocused by remember(state.conversationId) { mutableStateOf(false) }
    var mentionDismissed by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var mentionIndex by remember(state.conversationId) { mutableIntStateOf(0) }
    val queryRange = expertQuery(editorValue, inlineMentions)
    val mentionQuery = queryRange?.text
    var mentionDirectoryReady by remember(composerDraft) { mutableStateOf(false) }
    val expertLanguage = LocalConfiguration.current.locales[0].toLanguageTag()
    val mentionCandidates = remember(expertLanguage, availableExperts, expertSourceAvailable, mentionDirectoryReady, mentionQuery, pickerMembers) {
        if (!expertSourceAvailable || !mentionDirectoryReady) emptyList()
        else availableExperts?.agents.orEmpty().filter {
            it.availability == "active" && it.matches(mentionQuery.orEmpty(), expertLanguage)
        }.sortedByDescending { it.id in pickerMembers }
    }
    val mentionDetailsById = remember(availableExperts, expertLanguage) { mentionDescriptions(availableExperts?.agents.orEmpty(), expertLanguage) }
    val mentionsVisible = mentionFocused && mentionQuery != null && mentionDismissed != inputText &&
        (' ' !in mentionQuery || mentionCandidates.isNotEmpty())
    val context = LocalContext.current
    var pendingOriginal by remember(attachmentOwner, inspector) { mutableStateOf<OriginalRequest?>(null) }
    val openOriginal: (OriginalRequest) -> Unit = { pendingOriginal = it }
    LaunchedEffect(attachmentOwner, inspector, pendingOriginal) {
        val request = pendingOriginal ?: return@LaunchedEffect
        try {
            inspectorPreview = viewModel.openOriginal(attachmentOwner, request.message, request.part)
            inspector = ConversationInspector.Resources
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            android.widget.Toast.makeText(context, R.string.chat_attachment_open_failed, android.widget.Toast.LENGTH_SHORT).show()
        } finally {
            if (pendingOriginal == request) pendingOriginal = null
        }
    }
    var commandError by remember(state.conversationId) { mutableStateOf<String?>(null) }
    val permissionWords = rememberPermissionStrings()
    var slashCommandOutput by remember(composerDraft) { mutableStateOf<CommandDisplay?>(null) }
    var commandDismissed by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var attachments by composerDraft.attachments
    var attachmentMessage by composerDraft.notice
    var isImportingAttachments by composerDraft.importing
    val commandQuery = remember(inputText) { ComposerCommand.query(inputText) }
    val commandRunning = state.processingState.blocksInput
    fun hasQueueExtras() = isImportingAttachments || attachments.isNotEmpty() || composerDraft.mentions.isNotEmpty()
    val queueTextOnlyHint = hasQueueExtras() && commandRunning
    fun canClearQueuedText(original: String, revision: Long): Boolean =
        canMutateDraft() && !hasQueueExtras() && inputText == original &&
            composerDrafts.editRevision(state.conversationId) == revision
    val commandOwner = !state.conversationId.isNullOrBlank()
    var commandIndex by remember(composerDraft, commandQuery, commandRunning) { mutableIntStateOf(0) }
    var pendingCommand by remember(composerDraft) { mutableStateOf(false) }
    var queueBusy by remember(composerDraft) { mutableStateOf(false) }
    val commandCandidates = remember(commandQuery, commandLanguage, commandRunning, commandOwner) {
        if (commandQuery == null) emptyList()
        else ComposerCommand.entries.filter {
            it.validationError(commandRunning, commandOwner, commandLanguage) == null &&
                (it.startsWith(commandQuery) || it.descriptions[commandLanguage].contains(commandQuery, ignoreCase = true))
        }.sortedBy {
            when {
                it.name == commandQuery -> 0
                it.name.startsWith(commandQuery) -> 1
                it.startsWith(commandQuery) -> 2
                else -> 3
            }
        }
    }
    val commandsVisible = false
    fun openExpertPicker() {
        scope.launch {
            if (viewModel.prepareExpertPicker()) { expertSourceAvailable = true; showExpertManagement = false; showExpertPicker = true }
        }
    }
    // A handoff can finish hydrating without changing its bookmark or configuration revision.
    LaunchedEffect(state.conversationId, state.configurationRevision, state.executionHostBinding, presentationReady) {
        expertSourceAvailable = false
        val id = state.conversationId
        if (id == null) { expertSourceAvailable = true; return@LaunchedEffect }
        if (!presentationReady) return@LaunchedEffect
        expertSourceAvailable = try { viewModel.canReadExpertSource(id) }
        catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (_: Exception) { false }
        if (!expertSourceAvailable && !showExpertManagement) showExpertPicker = false
    }
    fun submitCurrentMessage() {
        if (state.currentModel == null) { showModelMenu = true; return }
        if (state.processingState.blocksInput || state.permissionBlocksSubmission || !canMutateDraft()) return
        val mentions = composerDraft.mentions
        val trimmed = if (mentions.isEmpty()) inputText.trim() else inputText
        if (!isImportingAttachments && (trimmed.isNotBlank() || attachments.isNotEmpty())) {
            scrollToBottomNonce += 1
            val sent = viewModel.sendMessage(
                trimmed,
                inlineMentions = mentions,
                messageMeta = attachmentMessageMeta(trimmed, attachments),
                attachments = attachments,
            )
            // The editor is empty from here. Its saved draft goes only after submission
            // CAS succeeds; a conflict puts it back.
            if (sent) { undoMention = null; slashCommandOutput = null; navigationKeyboard?.hide() }
        }
    }
    fun executeCommand(): Boolean {
        if (!canMutateDraft()) return false
        val original = inputText
        if (original.startsWith("//")) {
            if (!state.processingState.blocksInput) {
                val text = original.drop(1)
                applyEdit(MentionEdit(TextFieldValue(text, TextRange(text.length)),
                    composerDraft.mentions.mapNotNull { ref -> if (ref.start > 0) ref.copy(start = ref.start - 1) else null }))
                submitCurrentMessage()
            }
            return true
        }
        val parsed = ComposerCommand.parse(original) ?: return false
        if (pendingCommand) return true
        val command = parsed.first
        val invalid = ComposerCommand.invalidCopy[commandLanguage]
        if (command == null) { commandError = invalid; return true }
        val owner = viewModel.uiState.value
        val convId = owner.conversationId
        val running = owner.processingState.blocksInput
        command.validationError(running, !convId.isNullOrBlank(), commandLanguage, parsed.second)?.let {
            commandError = it
            return true
        }
        if (command == ComposerCommand.btw) {
            if (owner.conversationId != state.conversationId || editorValue.composition != null ||
                owner.taskChildOwner != null || owner.expertContextOwner != null || hasQueueExtras() ||
                !presentationReady || handoff?.blocked != false || (showConversations && !dualPane)) return true
            // Reopen an in-flight question without consuming the next one.
            if (continuity.side.value?.let { it.pending || it.promoting } == true) {
                conversationTools.ask("")
                return true
            }
            commandError = null
            commandDismissed = original
            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
            dismissNavigationKeyboard()
            conversationTools.ask(parsed.second)
            return true
        }
        if (command == ComposerCommand.now) {
            if (queueBusy || owner.permissionBlocksSubmission || hasQueueExtras()) return true
            val prompt = parsed.second.trim()
            val head = state.queuedMessages.firstOrNull()
            if (prompt.isEmpty() && head == null) {
                commandError = context.getString(R.string.chat_queue_empty)
                return true
            }
            val target = state.queueTargetRunId
            if (target == null || target != owner.queueTargetRunId || owner.conversationId != state.conversationId ||
                (prompt.isEmpty() && head != owner.queuedMessages.firstOrNull())) {
                commandError = context.getString(R.string.chat_queue_stale)
                return true
            }
            commandError = null
            commandDismissed = original
            // Idle text uses normal admission. A generic /now could cancel a new
            // turn on another device between rendering and receiving the request.
            if (target.isEmpty() && prompt.isNotEmpty()) {
                if (owner.currentModel == null) showModelMenu = true
                else if (viewModel.sendMessage(prompt)) scrollToBottomNonce += 1
                return true
            }
            if (convId == null) {
                commandError = ComposerCommand.selectConversationCopy[commandLanguage]
                return true
            }
            val revision = composerDrafts.editRevision(convId)
            pendingCommand = true
            scope.launch(kotlinx.coroutines.Dispatchers.Main.immediate) {
                try {
                    val result = if (prompt.isEmpty()) {
                        viewModel.steerQueuedMessageNow(convId, checkNotNull(head).id, target)
                    } else viewModel.enqueueMessageNow(convId, prompt, target)
                    if (result == null || viewModel.uiState.value.conversationId != convId) return@launch
                    if (canClearQueuedText(original, revision)) applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                    viewModel.sendSteeredMessage(convId, owner.activeResponseId.takeIf { target.isNotEmpty() }, result)
                } finally {
                    pendingCommand = false
                }
            }
            return true
        }
        if (command.runsInCore(parsed.second)) {
            commandError = null
            commandDismissed = original
            pendingCommand = true
            // JNI and paired-host requests finish off-thread. Resume on the view's dispatcher
            // before touching focus or committing edits to the current draft.
            scope.launch(kotlinx.coroutines.Dispatchers.Main.immediate) {
                try {
                    val receipt = viewModel.executeSlashCommand(convId, original.trim(), commandLocale.toLanguageTag())
                    if (!canMutateDraft() || viewModel.uiState.value.conversationId != convId) return@launch
                    val res = receipt.getOrElse {
                        commandError = it.message?.takeIf(String::isNotBlank) ?: invalid
                        return@launch
                    }
                    if (res.stateChanged) viewModel.reloadContextState()
                    if (command == ComposerCommand.rename || command == ComposerCommand.archive) viewModel.loadConversations()
                    if (!res.ok || res.kind == "error") {
                        commandError = res.output.ifBlank { invalid }
                        return@launch
                    }
                    if (command == ComposerCommand.guide && running && res.kind != "message") {
                        commandError = ComposerCommand.guideClosedCopy[commandLanguage]
                        return@launch
                    }
                    val unchanged = inputText == original
                    when {
                        res.kind == "message" -> {
                            if (unchanged) applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            val result = CommandDisplay(res.title.ifBlank { "/" + command.name }, res.output)
                            val expand = unchanged && result.isLong
                            if (expand) dismissNavigationKeyboard()
                            slashCommandOutput = result.copy(expanded = expand)
                        }
                        res.kind == "action" && res.action == "new_conversation" && unchanged -> {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            slashCommandOutput = null
                            viewModel.newConversation()
                        }
                        res.kind == "action" && res.action == "open_conversation" && res.argument.isNotBlank() -> {
                            if (unchanged) applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            slashCommandOutput = null
                            viewModel.openForkedConversation(res.argument)
                        }
                        res.kind == "action" && res.action == "open_model_picker" -> {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            showModelMenu = true
                        }
                        res.kind == "action" && res.action == "open_experts" -> {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            openExpertPicker()
                        }
                        res.kind == "action" && res.action == "toggle_plan" -> {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            inspector = ConversationInspector.Progress
                        }
                        res.kind == "action" && res.action == "steer_now" -> {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                            val head = state.queuedMessages.firstOrNull()
                            val target = state.queueTargetRunId
                            if (convId != null && head != null && target != null) {
                                val steered = viewModel.steerQueuedMessageNow(convId, head.id, target)
                                if (steered != null) {
                                    viewModel.sendSteeredMessage(convId, owner.activeResponseId.takeIf { target.isNotEmpty() }, steered)
                                }
                            }
                        }
                        res.prompt.isNotBlank() && res.kind == "prompt" -> {
                            if (!unchanged) return@launch
                            applyEdit(MentionEdit(TextFieldValue(res.prompt, TextRange(res.prompt.length)), emptyList()))
                            submitCurrentMessage()
                        }
                        unchanged -> commandError = invalid
                    }
                } finally {
                    pendingCommand = false
                }
            }
            return true
        }
        if (command == ComposerCommand.stop && !state.processingState.isGenerating) {
            commandError = context.getString(R.string.composer_command_no_run); return true
        }
        if (command == ComposerCommand.permissions) {
            viewModel.beginParameterEditing()
        }
        inputText = ""; commandError = null
        when (command) {
            ComposerCommand.model -> showModelMenu = true
            ComposerCommand.experts -> openExpertPicker()
            ComposerCommand.resources -> inspector = ConversationInspector.Resources
            ComposerCommand.permissions -> inspector = ConversationInspector.Settings
            ComposerCommand.plan -> inspector = ConversationInspector.Progress
            ComposerCommand.goal -> {
                initialGoalObjective = parsed.second.trim()
                inspector = ConversationInspector.Progress
            }
            ComposerCommand.search -> { conversationSearch = parsed.second; setShowConversations(true); dismissNavigationKeyboard() }
            ComposerCommand.stop -> if (state.processingState.isGenerating) {
                viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
            } else if (state.hostGoalInProgress) {
                inspector = ConversationInspector.Progress
            }
            else -> Unit
        }
        return true
    }
    fun completeCommand(command: ComposerCommand, executeIfNoArg: Boolean = true) {
        if (!canMutateDraft()) return
        if (command == ComposerCommand.btw && !state.conversationId.isNullOrBlank()) {
            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
            undoMention = null
            commandError = null
            dismissNavigationKeyboard()
            conversationTools.ask("")
            return
        }
        if (executeIfNoArg && !command.needsArgument) {
            val completed = "/${command.name}"
            applyEdit(MentionEdit(TextFieldValue(completed, TextRange(completed.length)), emptyList()))
            undoMention = null
            commandError = null
            executeCommand()
            return
        }
        val completed = "/${command.name} "
        applyEdit(MentionEdit(TextFieldValue(completed, TextRange(completed.length)), emptyList()))
        undoMention = null
        commandError = null
    }
    val mentionListState = rememberLazyListState()
    LaunchedEffect(mentionQuery) { mentionIndex = 0 }
    LaunchedEffect(mentionIndex, mentionsVisible) {
        if (mentionsVisible && mentionCandidates.isNotEmpty()) mentionListState.animateScrollToItem(mentionIndex.coerceIn(mentionCandidates.indices))
    }
    LaunchedEffect(mentionQuery != null, composerDraft) {
        mentionDirectoryReady = mentionQuery != null && viewModel.prepareExpertPicker()
    }
    fun selectMention(id: String, range: TextRange = queryRange?.let { TextRange(it.start, it.end) } ?: editorValue.selection) {
        if (!canMutateDraft() || preparingExpertPicker) return
        val candidate = viewModel.inlineMentionCandidate(id) ?: return
        val chosen = inlineMentions.firstOrNull { it.agentId == id } ?: candidate
        val before = MentionEdit(editorValue, inlineMentions)
        val inserted = insertExpert(editorValue, inlineMentions, range, chosen)
        applyEdit(inserted)
        undoMention = before to inserted
        mentionIndex = 0
    }

    val expertRejoin by viewModel.expertRejoinRequest.collectAsStateWithLifecycle()
    val expertRejoining by viewModel.expertRejoining.collectAsStateWithLifecycle()
    val expertRejoinError by viewModel.expertRejoinError.collectAsStateWithLifecycle()
    expertRejoin?.takeIf { it.conversationId == state.conversationId }?.let { request ->
        NolaAlertDialog(
            onDismissRequest = { viewModel.cancelExpertRejoin() },
            title = { Text(stringResource(R.string.expert_rejoin_action)) },
            text = { Column {
                Text(request.agent.name)
                Text(stringResource(R.string.expert_rejoin_guidance))
                expertRejoinError?.let {
                    Text(it, color = MaterialTheme.colorScheme.error)
                    TextButton(enabled = !expertRejoining, onClick = { viewModel.refreshExpertRejoin() }) {
                        Text(stringResource(R.string.common_refresh))
                    }
                }
            } },
            confirmButton = { TextButton(enabled = !expertRejoining, onClick = { viewModel.confirmExpertRejoin() }) {
                Text(stringResource(R.string.expert_rejoin_action))
            } },
            dismissButton = { TextButton(enabled = !expertRejoining, onClick = { viewModel.cancelExpertRejoin() }) {
                Text(stringResource(R.string.common_cancel))
            } }
        )
    }
    var showRuntimePermissionSettings by rememberSaveable { mutableStateOf(false) }
    if (showRuntimePermissionSettings) {
        NolaAlertDialog(
            onDismissRequest = { showRuntimePermissionSettings = false },
            title = { Text(stringResource(R.string.permission_settings_title)) },
            text = { Text(stringResource(R.string.permission_settings_guidance)) },
            confirmButton = { TextButton(onClick = {
                val intent = Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.parse("package:${context.packageName}"))
                context.startActivity(intent)
                showRuntimePermissionSettings = false
            }) { Text(stringResource(R.string.permission_settings_open)) } },
            dismissButton = { TextButton(onClick = { showRuntimePermissionSettings = false }) {
                Text(stringResource(R.string.common_cancel))
            } }
        )
    }
    var actionMessageId by rememberSaveable(state.conversationId) { mutableStateOf<String?>(null) }
    val actionMessage = actionMessageId?.let { id ->
        state.activeAssistantMessage()?.takeIf { !state.processingState.isGenerating && it.presentationId == id }
            ?: state.messages.firstOrNull { it.presentationId == id }
    }
    val transcriptStates = rememberSaveableStateHolder()
    val currentModel = state.currentModel
    val isWebHostModel = currentModel?.source == ModelInfo.ModelSource.WebHost
    val remoteAccess = isWebHostModel || state.executionHostBinding != null
    val shareSources = remoteAccess && state.pairedSourcesEnabled && activeGrantHost == state.pairedHostIdentity
    // The confirmed handoff already identifies the destination. Don't briefly
    // label it as a local chat while the host's model catalogue is loading.
    val displayComputerName = handoff?.takeIf { it.held }?.computerName?.takeIf(String::isNotBlank)
        ?: state.hostDisplayName?.takeIf(String::isNotBlank)
    val disconnected = isWebHostModel && state.hostOnline == false
    val hostTarget = if (isWebHostModel && state.pairedHostIdentity.isNotBlank()) ChatViewModel.HostConversationTarget(state) else null
    LaunchedEffect(hostTarget) {
        if (hostTarget != null) viewModel.refreshHostWorkspace(hostTarget)
    }
    fun importAttachmentUris(uris: List<Uri>, target: ConversationComposerDraft = composerDraft) {
        if (uris.isEmpty()) return
        target.importing.value = true; target.notice.value = context.getString(R.string.chat_attachment_importing)
        scope.launch {
            try {
                val result = attachmentImporter.import(AndroidAttachmentImportRequest(uris, if (isWebHostModel) viewModel::parseDocumentAttachmentOnHost else null))
                val merged = target.attachments.value + result.attachments
                target.attachments.value = merged.takeLast(MAX_CHAT_ATTACHMENTS)
                target.notice.value = when {
                    result.attachments.isEmpty() -> context.getString(R.string.chat_attachment_import_failed)
                    result.failedCount > 0 -> context.getString(R.string.chat_attachment_partial_failure, result.failedCount)
                    merged.size > MAX_CHAT_ATTACHMENTS -> context.getString(R.string.chat_attachment_limit)
                    else -> null
                }
            } finally { target.importing.value = false }
        }
    }
    fun importPastedTextAttachment(pastedText: String, target: ConversationComposerDraft = composerDraft) {
        if (pastedText.isEmpty()) return
        target.importing.value = true; target.notice.value = context.getString(R.string.chat_attachment_importing)
        val existingNames = target.attachments.value.map { it.name }
        scope.launch {
            try {
                val coordinator = attachmentImporter as? AndroidAttachmentImportCoordinator ?: AndroidAttachmentImportCoordinator(context)
                val merged = target.attachments.value + coordinator.importPastedText(pastedText, existingNames)
                target.attachments.value = merged.takeLast(MAX_CHAT_ATTACHMENTS)
                target.notice.value = if (merged.size > MAX_CHAT_ATTACHMENTS) context.getString(R.string.chat_attachment_limit) else null
            } catch (c: kotlinx.coroutines.CancellationException) { throw c }
            catch (_: Exception) { target.notice.value = context.getString(R.string.chat_attachment_import_failed) }
            finally { target.importing.value = false }
        }
    }
    val attachmentPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        composerDrafts.consumePicker()?.let { importAttachmentUris(uris, it) }
    }
    val photoPicker = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(MAX_CHAT_ATTACHMENTS)) { uris ->
        composerDrafts.consumePicker()?.let { importAttachmentUris(uris, it) }
    }
    val agentRuntimePermissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { grants ->
        viewModel.consumeLaunchedAgentPermission(AndroidAgentPermissionAction.RuntimePermissions::class.java)?.let { action ->
            viewModel.completeLocalRuntimePermission(action.requestId, grants)
            val activity = context.permissionRecoveryActivity()
            if (activity != null && requiresRuntimePermissionSettings(grants) { androidx.core.app.ActivityCompat.shouldShowRequestPermissionRationale(activity, it) }) {
                showRuntimePermissionSettings = true
            }
        }
    }
    val agentDocumentLauncher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        viewModel.consumeLaunchedAgentPermission(AndroidAgentPermissionAction.OpenDocument::class.java)?.let { viewModel.completeLocalScopedResource(it.requestId, uri, it.write) }
    }
    val agentPhotoLauncher = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        viewModel.consumeLaunchedAgentPermission(AndroidAgentPermissionAction.PickVisualMedia::class.java)?.let { viewModel.completeLocalScopedResource(it.requestId, uri, write = false, persistable = false) }
    }
    var sourcePermissionResult by remember { mutableStateOf<kotlinx.coroutines.CompletableDeferred<Boolean>?>(null) }
    val sourceHealthLauncher = rememberLauncherForActivityResult(AndroidHealthDataSource.permissionContract()) { granted ->
        sourcePermissionResult?.complete(granted.any(AndroidHealthDataSource.readPermissions::contains))
    }
    DisposableEffect(accessOwner) { onDispose { sourcePermissionResult?.cancel() } }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { sourcePermissionResult?.complete(it) }
    val requestSourcePermission: suspend (String) -> Boolean = { id ->
        check(sourcePermissionResult == null)
        val result = kotlinx.coroutines.CompletableDeferred<Boolean>()
        sourcePermissionResult = result
        try {
            val permission = com.nola.core.AndroidConversationDataTools.permissions[id]
            if (permission == null) sourceHealthLauncher.launch(AndroidHealthDataSource.readPermissions) else permissionLauncher.launch(permission)
            result.await()
        } finally { sourcePermissionResult = null }
    }
    val agentHealthLauncher = rememberLauncherForActivityResult(AndroidHealthDataSource.permissionContract()) { granted ->
        viewModel.consumeLaunchedAgentPermission(AndroidAgentPermissionAction.HealthConnect::class.java)?.let {
            viewModel.completeLocalHealthPermission(it.requestId, granted.any(AndroidHealthDataSource.readPermissions::contains))
        }
    }

    val visiblePermissionAction = state.agentPermissionAction ?: expertReplies.values.flatten().firstNotNullOfOrNull { it.permissionAction }
    LaunchedEffect(visiblePermissionAction?.requestId) {
        val action = visiblePermissionAction ?: return@LaunchedEffect
        if (!viewModel.beginLaunchedAgentPermission(action)) return@LaunchedEffect
        try {
            when (action) {
                is AndroidAgentPermissionAction.RuntimePermissions -> agentRuntimePermissionLauncher.launch(action.permissions.toTypedArray())
                is AndroidAgentPermissionAction.OpenDocument -> agentDocumentLauncher.launch(action.mimeTypes.toTypedArray())
                is AndroidAgentPermissionAction.PickVisualMedia -> agentPhotoLauncher.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                is AndroidAgentPermissionAction.HealthConnect -> agentHealthLauncher.launch(AndroidHealthDataSource.readPermissions)
                else -> viewModel.clearLaunchedAgentPermission(action.requestId)
            }
        } catch (c: kotlinx.coroutines.CancellationException) { throw c }
        catch (_: Exception) {
            viewModel.clearLaunchedAgentPermission(action.requestId)
            when (action) {
                is AndroidAgentPermissionAction.RuntimePermissions -> viewModel.completeLocalRuntimePermission(action.requestId, emptyMap())
                is AndroidAgentPermissionAction.OpenDocument -> viewModel.completeLocalScopedResource(action.requestId, null, action.write)
                is AndroidAgentPermissionAction.PickVisualMedia -> viewModel.completeLocalScopedResource(action.requestId, null, write = false, persistable = false)
                is AndroidAgentPermissionAction.HealthConnect -> viewModel.completeLocalHealthPermission(action.requestId, false)
                else -> Unit
            }
        }
    }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        viewModel.loadAvailableModels()
        viewModel.onConversationForeground()
    }

    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { viewModel.onConversationBackground() }
    OnCoreChange("models", "agents") { viewModel.onModelsOrBotsChanged() }
    // Another client can change the model, the thinking level or the permission of the open chat.
    OnCoreChange("conversation_state") { viewModel.followOpenConversation() }
    // A turn that something else started in this chat.
    val coreLive by com.nola.data.local.coreChanges().live.collectAsStateWithLifecycle()
    LaunchedEffect(state.conversationId, state.conversationId in coreLive) {
        if (state.conversationId in coreLive) viewModel.followOpenConversation()
    }
    // Rows also show the name and avatar of their Bot and the model in use.
    OnCoreChange("conversations", "agents", "models") { viewModel.loadConversations() }
    OnCoreChange("data_sources", "capabilities") { viewModel.refreshDataSourceCatalog() }
    OnCoreChange("agents") { viewModel.refreshConversationExperts() }
    OnCoreChange("permissions", "settings") { viewModel.refreshDefaults() }

    BackHandler(enabled = inspector != null || showExpertPicker || showContextSheetOpen) {
        when {
            showContextSheetOpen -> showContextSheetOpen = false
            inspector != null -> inspector = null
            showExpertPicker -> if (showExpertManagement && expertSourceAvailable) showExpertManagement = false else { showExpertManagement = false; showExpertPicker = false }
            else -> { dismissNavigationKeyboard(); viewModel.loadConversations(); setShowConversations(true) }
        }
    }

    if (showExpertPicker) {
        com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = { showExpertPicker = false; showExpertManagement = false }, grouped = true) {
            if (showExpertManagement) {
                ExpertManagementPanel(viewModel, onBack = {
                    showExpertManagement = false
                    if (expertSourceAvailable) viewModel.refreshConversationExperts() else showExpertPicker = false
                })
            } else Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 12.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.chat_experts), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    TextButton(onClick = { showExpertManagement = true }, modifier = Modifier.testTag("chat.experts.manage").heightIn(min = 48.dp)) { Text(stringResource(R.string.expert_manage)) }
                }
                Text(stringResource(R.string.chat_experts_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(bottom = 12.dp))
                val agents = availableExperts?.agents.orEmpty().filter { expertSourceAvailable && it.availability == "active" }
                if (agents.isEmpty()) Text(stringResource(R.string.chat_experts_empty), modifier = Modifier.padding(vertical = 20.dp))
                else LazyColumn(Modifier.weight(1f, fill = false).testTag("chat.experts.list")) {
                    itemsIndexed(agents, key = { _, agent -> agent.id }, contentType = { _, _ -> "expert_picker_row" }) { position, agent ->
                        val chosen = agent.id in selectedExpertIds
                        Column(Modifier.nolaGroupItem(position == 0, position == agents.lastIndex)) {
                            if (position > 0) NolaGroupDivider(inset = 68.dp)
                            Row(
                                Modifier.fillMaxWidth().selectable(chosen, role = Role.Checkbox) { selectMention(agent.id, editorValue.selection); showExpertPicker = false }
                                    .heightIn(min = 60.dp).padding(horizontal = 16.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                NolaExpertAvatar(agent.shownName(expertLanguage), agent.color, 40.dp)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(agent.shownName(expertLanguage), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    mentionDetailsById[agent.id]?.takeIf { it.isNotBlank() }?.let {
                                        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                                if (chosen) Icon(NolaIcons.Check, null, Modifier.size(18.dp))
                            }
                            if (pickerMembers[agent.id]?.let { it.agentRevision != agent.revision } == true) {
                                TextButton(onClick = { viewModel.requestLatestExpert(agent.id) }, modifier = Modifier.align(Alignment.End).heightIn(min = 48.dp)) { Text(stringResource(R.string.expert_rejoin_action)) }
                            }
                        }
                    }
                }
                Spacer(Modifier.height(12.dp))
            }
        }
    }

    if (inspector != null || showContextSheetOpen) {
        var sheetSaving by remember { mutableStateOf(false) }
        var sheetDirty by remember { mutableStateOf(false) }
        var sheetDismissTick by remember { mutableIntStateOf(0) }
        val requestSheetDismiss = {
            when (com.nola.ui.components.editorDismissDecision(sheetSaving, sheetDirty)) {
                com.nola.ui.components.EditorDismissDecision.Allow -> { inspector = null; showContextSheetOpen = false }
                com.nola.ui.components.EditorDismissDecision.Busy -> Unit
                com.nola.ui.components.EditorDismissDecision.ConfirmDiscard -> sheetDismissTick += 1
            }
        }
        val inspectorSheetState = com.nola.ui.components.rememberGuardedEditorSheetState(sheetSaving, sheetDirty) { sheetDismissTick += 1 }
        com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = requestSheetDismiss, sheetState = inspectorSheetState, grouped = true) {
            Box(Modifier.fillMaxWidth().fillMaxHeight(0.92f).imePadding().navigationBarsPadding()) {
                when {
                    showContextSheetOpen -> {
                        LaunchedEffect(showContextSheetOpen, showContextSheet) { viewModel.refreshDataSourceCatalog() }
                        val conv = activeConversation
                        val convTitle = ConversationTitlePresentationPolicy.displayTitle(conv?.title, conv?.id ?: state.conversationId, stringResource(R.string.chat_new_chat))
                        ChatContextScreen(
                            displayMode = showContextSheet, conversationId = state.conversationId.orEmpty(), conversationTitle = convTitle,
                            loadBotContext = if (activeBotConversation != null) viewModel::botContext else null,
                            botStreaming = state.processingState.isGenerating,
                            contextUsage = state.contextUsageDetail, sessionMemory = state.sessionMemory, knowledgePoints = state.knowledgePoints,
                            conversationWiki = state.conversationWiki, longTermMemory = state.longTermMemory, userPreferences = state.userPreferences,
                            mcpServers = state.mcpServers, uploadedSkills = state.uploadedSkills, hostUploadedSkills = state.hostUploadedSkills,
                            hostUploadedDocuments = state.hostUploadedDocuments, hostMcpServers = state.hostMcpServers, uploadedDocuments = state.uploadedDocuments,
                            dataSources = state.dataSources,
                            selectedDataSourceIds = if (!remoteAccess || shareSources) state.selectedDataSourceIds else emptyList(),
                            selectableSourceIds = if (!remoteAccess || shareSources) state.selectableSourceIds else emptySet(),
                            restrictedSourceActions = if (!remoteAccess || shareSources) state.restrictedSourceActions else emptyMap(),
                            onDataSourceEnabledChange = { id, allowed -> viewModel.setConversationDataSourceEnabled(id, allowed) { requestSourcePermission(id) } },
                            onDataSourceRestoreDefault = viewModel::restoreConversationDataSourceDefault,
                            onSessionMemoryChange = viewModel::updateSessionMemory, onConversationKnowledgeChange = viewModel::updateConversationKnowledge,
                            onLongTermMemoryChange = viewModel::updateLongTermMemory, onUserPreferencesChange = viewModel::updateUserPreferences,
                            onSkillToggle = viewModel::toggleSkill, onSaveSkill = viewModel::saveSkill, onSkillDelete = viewModel::deleteSkill,
                            onDocumentAdd = viewModel::addDocument, onDocumentDelete = viewModel::deleteDocument,
                            onSaveMemoryProfile = viewModel::saveMemoryProfile, onCompact = viewModel::compactNow,
                            onReload = viewModel::reloadContextState, onSearchMemory = viewModel::searchMemoryForContext,
                            onDismissGuardStateChange = { s, d -> sheetSaving = s; sheetDirty = d },
                            dismissAttemptTick = sheetDismissTick, onBack = { showContextSheetOpen = false },
                        )
                    }
                    inspector == ConversationInspector.Progress -> ConversationProgressPanel(
                        sessionTitle = activeConversation?.title,
                        state = state, load = viewModel::loadConversationProgress, pendingControl = viewModel::pendingGoalControl,
                        submitControl = viewModel::submitGoalControl, onClose = { initialGoalObjective = ""; inspector = null },
                        discardControl = viewModel::discardPendingGoalControl, initialObjective = initialGoalObjective,
                        controlDispatch = viewModel::controlDispatch,
                        expertChildren = { convId ->
                            key(convId, state.executionHostBinding) {
                                ExpertChildTree(convId, load = { viewModel.loadExpertChildren(convId, it) }, onOpen = { expertHistoryTarget = it })
                            }
                        },
                    )
                    inspector == ConversationInspector.Resources -> ConversationResourcesPanel(
                        state = state, onClose = { inspectorPreview = null; inspector = null },
                        onOpenOriginal = openOriginal, openingId = pendingOriginal?.part?.attachmentId,
                        selectedPreview = inspectorPreview, onSelectPreview = { inspectorPreview = it },
                    )
                    showMoreSettings -> ChatMoreSettingsScreen(
                        selectedModel = state.currentModel, contextUsage = state.contextUsageDetail, agentModeEnabled = state.agentMode,
                        permissionMode = state.permissionMode, hybridDeviceToolsEnabled = state.hybridDeviceToolsEnabled,
                        hybridDeviceCapabilities = state.hybridDeviceCapabilities,
                        pairedHostIdentity = state.pairedHostIdentity.takeIf { it == activeGrantHost }.orEmpty(),
                        autoCompactTriggerPercent = state.autoCompactTriggerPercent, responseStyleOverride = state.responseStyleOverride,
                        uploadedSkills = state.uploadedSkills, hostUploadedSkills = state.hostUploadedSkills, hostUploadedDocuments = state.hostUploadedDocuments,
                        hostMcpServers = state.hostMcpServers, hostComputerUseStatus = state.hostComputerUseStatus, hostNativeBrowserStatus = state.hostNativeBrowserStatus,
                        draftParameters = state.currentParameters, reasoningEfforts = state.availableReasoningEfforts,
                        conversationId = state.conversationId, generationOverride = state.generationOverride,
                        onAgentModeChange = viewModel::setAgentMode, onPermissionModeChange = viewModel::savePermissionMode,
                        onHybridDeviceToolsChange = { viewModel.setHybridDeviceToolsEnabled(state.pairedHostIdentity, it) },
                        onHybridDeviceCapabilityChange = { capability, enabled ->
                            viewModel.setHybridDeviceCapability(state.pairedHostIdentity, capability, enabled)
                        },
                        onForgetHostPairing = viewModel::forgetHostPairing, onAutoCompactPercentChange = viewModel::setAutoCompactPercent,
                        onResponseStyleChange = viewModel::saveResponseStyle, onSaveParameters = viewModel::saveModelParameters,
                        onSaveGenerationOverride = viewModel::saveGenerationOverride, onReloadParameters = viewModel::beginParameterEditing,
                        onOpenContextSettings = { viewModel.refreshDataSourceCatalog(); showContextSheet = ContextDisplayMode.Context; showContextSheetOpen = true },
                        onOpenSkillLibrary = { showContextSheet = ContextDisplayMode.Skills; showContextSheetOpen = true },
                        onDismissGuardStateChange = { s, d -> sheetSaving = s; sheetDirty = d },
                        dismissAttemptTick = sheetDismissTick, onBack = { inspector = null },
                    )
                }
            }
        }
    }

    if (pairingHost) key(accessOwner) {
        HostPairingSheet(
            onDismiss = { pairingHost = false },
            onVerified = {
                pairingHost = false
                viewModel.loadAvailableModels()
            },
        )
    }

    if (showAccess) key(accessOwner, state.executionHostBinding, state.currentModel?.source, state.pairedHostIdentity, shareSources) {
        ConversationAccessSheet(
            cacheKey = accessOwner, remote = remoteAccess, shareSources = shareSources, agentMode = state.agentMode,
            supportsTools = state.currentModel?.executionCapabilities?.toolCalls == true,
            openModels = { showAccess = false; onOpenModels() }, load = { viewModel.conversationAccess(accessOwner) },
            change = { group, allowed -> viewModel.conversationAccess(accessOwner, group, allowed) },
            loadSources = { viewModel.conversationAccessSources(accessOwner) },
            changeSource = { id, allowed -> viewModel.conversationAccessSources(accessOwner, id, allowed) { requestSourcePermission(id) } },
            openDataSources = { showAccess = false; showContextSheet = ContextDisplayMode.Sources; showContextSheetOpen = true },
            openSettings = { showAccess = false; viewModel.beginParameterEditing(); inspector = ConversationInspector.Settings },
            openHost = { showAccess = false; onOpenHost() }, dismiss = { showAccess = false },
        )
    }
    if (showIMSearch) {
        com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = { showIMSearch = false }) {
            Column(Modifier.fillMaxWidth().fillMaxHeight(.92f).imePadding().navigationBarsPadding().padding(16.dp)) {
                val query = imSearch.trim()
                val matches = remember(surfaceMessages, query) { if (query.isEmpty()) emptyList() else surfaceMessages.filter { it.text.contains(query, ignoreCase = true) } }
                NolaTextField(
                    value = imSearch, onValueChange = { imSearch = it }, label = { Text(stringResource(R.string.chat_search_loaded_title)) }, singleLine = true,
                    trailingIcon = if (imSearch.isNotEmpty()) ({ IconButton(onClick = { imSearch = "" }) { Icon(NolaIcons.Close, stringResource(R.string.common_dismiss)) } }) else null,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(stringResource(R.string.chat_search_loaded_scope), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
                if (query.isNotEmpty() && matches.isEmpty()) {
                    Text(stringResource(R.string.chat_no_search_results), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
                } else LazyColumn(Modifier.weight(1f, fill = false).heightIn(max = 480.dp)) {
                    items(matches, key = { it.id }, contentType = { "search_match_row" }) { matched ->
                        Text(matched.text, modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm))
                            .clickable(role = Role.Button) { pendingScrollToMessageId = matched.id; showIMSearch = false }
                            .heightIn(min = 48.dp).padding(horizontal = 8.dp, vertical = 12.dp),
                            style = MaterialTheme.typography.bodyLarge, maxLines = 4, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }

    val navigationDirection = if (androidx.compose.ui.platform.LocalLayoutDirection.current == androidx.compose.ui.unit.LayoutDirection.Rtl) -1 else 1
    val navigationState = remember { SeekableTransitionState(showConversations) }
    val navigationTransition = rememberTransition(navigationState, label = "conversationNavigation")
    LaunchedEffect(showConversations) {
        if (!showConversations && openingComputerChat != null) navigationState.snapTo(false)
        else navigationState.animateTo(showConversations)
    }
    openingComputerChat?.let { owner ->
        val resolved = handoff?.blocked == true || (handoff?.held == true && !openingBookmark &&
            (presentationReady || state.processingState == ProcessingState.Error))
        if (showConversations || state.conversationId != owner ||
            (resolved && (dualPane || !navigationState.currentState))) {
            // Reveal either the actual transcript or its actionable error page.
            LaunchedEffect(owner) {
                androidx.compose.runtime.withFrameNanos { }
                openingComputerChat = null
                inlineSelection = null
                showComputerConversations = false
            }
        }
    }
    ConversationBackGestureHandler(
        canHandleBack = !dualPane && !showConversations && inspector == null &&
            !showExpertPicker && !showContextSheetOpen && !showActions && !showIMSearch,
        navigationState = navigationState,
        onNavigateBack = {
            dismissNavigationKeyboard()
            viewModel.loadConversations()
            setShowConversations(true)
        },
    )
    val conversationListPane: @Composable () -> Unit = {
        ConversationListScreen(
            conversations = conversationCatalog,
            directoryLoaded = directorySnapshot != null,
            currentConversationId = opening?.id ?: state.conversationId,
            loadingConversationId = opening?.takeIf { it.selectedInDirectory && it.showProgress }?.id,
            onCancelSelection = if (choosingHostConversation) ::returnToHostDraft else null,
            onHandoff = ::chooseComputerConversation,
            handoffReleasing = releasing,
            handoffReturned = returned && !releaseFailed,
            onConversationSelected = { id ->
                dismissNavigationKeyboard()
                scope.launch {
                    if (viewModel.openFromDirectory(id)) setShowConversations(false)
                }
            },
            onNewConversation = {
                setShowConversations(false)
                dismissNavigationKeyboard()
                viewModel.newConversation()
            },
            onConnectHost = if (!canHandoff) ::chooseComputerConversation else null,
            onDeleteConversation = { viewModel.deleteConversation(it) },
            onRenameConversation = viewModel::renameConversation,
            onShelve = viewModel::shelve,
            search = conversationSearch,
            onSearchChange = { conversationSearch = it },
            listState = conversationListState,
            previews = conversationPreviews,
            computerNames = computerPairing?.namesByHost.orEmpty(),
            draftFor = { composerDrafts.forConversation(it).previewText },
            experts = conversationExperts,
            activity = conversationActivity,
            onLoadPreview = viewModel::loadConversationPreview,
            error = if (releaseFailed) stringResource(R.string.handoff_return_failed) else conversationListError,
            onRetry = { continuity.releaseFailed.value = false; viewModel.loadConversations(); inlineHostRefreshTick += 1 },
            hostDirectory = inlineHostDirectory,
            hostComputers = inlineHostComputers,
            hostLoading = inlineHostLoading,
            hostError = inlineHostError?.let { stringResource(it) },
            selectedHostId = inlineHostSelectedId,
            onSelectHostComputer = { hostId ->
                if (inlineHostDirectory?.source?.hostId != hostId) inlineHostDirectory = null
                inlineHostSelectedId = hostId
                earlierHostPage = null
                inlineHostRefreshTick += 1
            },
            onRefreshHostDirectory = {
                earlierHostPage = null
                inlineHostRefreshTick += 1
            },
            onLoadEarlierHostConversations = inlineHostDirectory?.takeIf { it.nextOffset != null }?.let { dir ->
                {
                    if (!inlineHostLoading && inlineHostDirectory === dir) {
                        earlierHostPage = dir
                        inlineHostRefreshTick += 1
                    }
                }
            },
            onHostConversationSelected = { dir, row ->
                if (!showComputerConversations && !releasing && dir === inlineHostDirectory && !row.locked) {
                    dismissNavigationKeyboard()
                    preferredComputer = dir.source.hostId
                    inlineSelection = dir to row
                    showComputerConversations = true
                }
            },
        )
    }
    val activeChatPane: @Composable () -> Unit = {

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(NolaColors.chatBackground)
    ) {
        val conversationTitle = ConversationTitlePresentationPolicy.displayTitle(
            activeConversation?.title,
            state.conversationId,
            stringResource(R.string.chat_new_chat)
        )
        val activeBackendForHeader = remember(state.executionBackends, state.currentExecutionBackend) {
            state.executionBackends.firstOrNull { it.id == state.currentExecutionBackend }
        }
        val activeHostModelLabel = if (state.currentExecutionBackend != "nola") {
            val agentName = activeBackendForHeader?.displayName ?: state.currentExecutionBackend
            val extModelId = state.activeHostModelOverride?.takeIf { it.isNotBlank() && it != "web-host" }
                ?: activeBackendForHeader?.defaultModelId
            val extModelLabel = activeBackendForHeader?.models?.firstOrNull { it.id == extModelId }?.displayName ?: extModelId
            listOfNotNull(agentName, extModelLabel).filter { it.isNotBlank() }.joinToString(" · ")
        } else {
            val override = state.activeHostModelOverride?.takeIf { it.isNotBlank() && it != "web-host" }
            override?.let { ov ->
                state.hostModels.firstOrNull { it.profileId == ov || it.modelName == ov }
                    ?.let { it.displayName.ifBlank { it.modelName.ifBlank { ov } } }
                    ?: ov
            }
                ?: state.hostDefaultModelName?.takeIf { it.isNotBlank() }
                ?: stringResource(if (handoff?.held == true) R.string.host_model_inherited else R.string.onboarding_choose_model)
        }
        val efforts = state.availableReasoningEfforts
        val savingReasoning by viewModel.savingReasoningPreference.collectAsStateWithLifecycle()
        val topBarCanvas = MaterialTheme.colorScheme.background
        val statusDotColor = when {
            state.processingState == ProcessingState.AwaitingRecovery -> NolaColors.danger
            isWebHostModel && state.hostOnline == false -> NolaColors.danger
            isWebHostModel && state.hostOnline == null -> MaterialTheme.colorScheme.outline
            state.permissionRequest != null -> NolaColors.warning
            currentModel == null -> null
            else -> NolaColors.success
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(
                    Brush.verticalGradient(
                        0f to topBarCanvas.copy(alpha = 0.94f),
                        0.68f to topBarCanvas.copy(alpha = 0.70f),
                        1f to Color.Transparent,
                    )
                )
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            // The list is out of sight, so the button says that another chat needs the person.
            val coreLive by com.nola.data.local.coreChanges().live.collectAsStateWithLifecycle()
            val waitsElsewhere = conversationActivity.any { (id, other) -> id != state.conversationId && other.isWaitingForUser } ||
                coreLive.any { (id, other) -> id != state.conversationId && other.waiting }
            val back = listOfNotNull(stringResource(R.string.common_back),
                if (waitsElsewhere) stringResource(R.string.conversations_waiting) else null).joinToString(" · ")
            if (!dualPane) {
                TopBarActionIconButton(
                    label = back,
                    testTag = "chat.conversation.back",
                    onClick = { dismissNavigationKeyboard(); viewModel.loadConversations(); setShowConversations(true) },
                ) {
                    Icon(painterResource(R.drawable.nola_back), contentDescription = back,
                        modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
                    if (waitsElsewhere) Box(Modifier.align(Alignment.TopEnd).padding(7.dp).size(7.dp).background(NolaColors.warning, CircleShape))
                }
            }

            Box(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .onSizeChanged { titleWidth = it.width },
                contentAlignment = Alignment.Center,
            ) {
                if (activeBotConversation != null) {
                    val botInteraction = remember { MutableInteractionSource() }
                    Row(
                        modifier = Modifier
                            .heightIn(min = 48.dp)
                            .nolaTactilePress(
                                interactionSource = botInteraction,
                                pressedScale = NolaMotion.tactileRowScale,
                            )
                            .testTag("chat.botHeader")
                            .clickable(
                                interactionSource = botInteraction,
                                indication = null,
                            ) { showModelMenu = true }
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        com.nola.ui.components.NolaBotAvatarBadge(
                            name = activeBotConversation.botName.orEmpty(),
                            avatarColor = activeBotConversation.botAvatarColor,
                            avatarImage = activeBotConversation.botAvatarImage,
                            size = 26.dp,
                        )
                        val botTargetSubtitle = when {
                            isWebHostModel -> activeHostModelLabel
                            currentModel != null -> currentModel.name
                            else -> stoppedModel.orEmpty()
                        }
                        Column(
                            modifier = Modifier.weight(1f, fill = false),
                            verticalArrangement = Arrangement.spacedBy(1.dp),
                        ) {
                            Text(
                                text = activeBotConversation.botName.orEmpty(),
                                style = MaterialTheme.typography.titleSmall.copy(fontSize = 15.sp, lineHeight = 19.sp),
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (botTargetSubtitle.isNotBlank()) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    if (statusDotColor != null) {
                                        Box(Modifier.size(6.dp).background(statusDotColor, CircleShape))
                                    }
                                    Text(
                                        text = botTargetSubtitle,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (modelStopped) NolaColors.warning else MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                        Icon(NolaIcons.ChevronDown, contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                    }
                } else {
                val modelInteraction = remember { MutableInteractionSource() }
                Row(
                    modifier = Modifier
                        .heightIn(min = 48.dp)
                        .nolaTactilePress(
                            interactionSource = modelInteraction,
                            pressedScale = NolaMotion.tactileRowScale,
                        )
                        .testTag("chat.modelPicker")
                        .clickable(
                            interactionSource = modelInteraction,
                            indication = null,
                        ) { showModelMenu = true }
                        .padding(horizontal = 14.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    if (statusDotColor != null) {
                        Box(Modifier.size(7.dp).background(statusDotColor, CircleShape))
                    }
                    Text(
                        text = when {
                            isWebHostModel -> activeHostModelLabel
                            currentModel != null -> currentModel.name
                            stoppedModel != null -> stoppedModel
                            state.modelCatalogLoaded && state.availableModels.isEmpty() -> stringResource(R.string.chat_no_model_configured)
                            else -> stringResource(R.string.onboarding_choose_model)
                        },
                        modifier = Modifier.weight(1f, fill = false),
                        style = MaterialTheme.typography.titleSmall.copy(fontSize = 14.sp, lineHeight = 18.sp),
                        fontWeight = FontWeight.SemiBold,
                        color = if (modelStopped) NolaColors.warning else MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Icon(NolaIcons.ChevronDown, contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                }
                }
                NolaMenu(
                    expanded = showModelMenu, onDismissRequest = { showModelMenu = false },
                    modifier = Modifier.width(modelMenuWidth).heightIn(max = 480.dp),
                    offset = DpOffset((with(LocalDensity.current) { titleWidth.toDp() } - modelMenuWidth) / 2, 4.dp),
                ) {
                    if (isWebHostModel) {
                        DropdownMenuItem(
                            text = { Text(activeHostModelLabel) },
                            leadingIcon = { Icon(painterResource(R.drawable.nola_host), null) },
                            modifier = Modifier.testTag("chat.host.model.pill"),
                            onClick = { showModelMenu = false; hostSheetInitialTab = 1; showHostWorkspaceSheet = true },
                        )
                    }
                    val thinking: @Composable () -> Unit = {
                        ReasoningEffortChoice(
                            efforts, state.currentParameters.reasoningPreference ?: state.currentParameters.reasoningTier ?: "automatic",
                            enabled = !savingReasoning && !state.processingState.blocksInput, onSelect = viewModel::selectReasoningPreference,
                        )
                    }
                    // A borrowed chat stays on its source computer. Its model can still be
                    // selected using the Host model row above.
                    if (handoff?.held == true) { thinking(); return@NolaMenu }
                    ChatBotChoices(
                        composerBots, composerBots.firstNotNullOfOrNull { it.hostId }?.let { computerPairing?.namesByHost?.get(it) },
                        activeBotConversation, hasMessages = state.messages.isNotEmpty(), enabled = !choosingBot,
                    ) { record -> showModelMenu = false; viewModel.chooseBot(record) }
                    val botSettings: @Composable () -> Unit = {
                        DropdownMenuItem(
                            modifier = Modifier.testTag("chat.bot.settings"),
                            text = { Text(com.nola.ui.components.rememberBotEditorStrings()("settings"), style = MaterialTheme.typography.bodyMedium) },
                            leadingIcon = { ChatMenuMark(NolaIcons.Settings) },
                            onClick = { showModelMenu = false; showBotSettingsSheet = true },
                        )
                    }
                    // A Bot of the computer uses the models there. They are behind the row above.
                    if (activeBotConversation != null && hostBot) { thinking(); return@NolaMenu }
                    val sourceOrder = listOf(ModelInfo.ModelSource.Local, ModelInfo.ModelSource.WebHost, ModelInfo.ModelSource.Cloud)
                    // A Bot of this phone does not run on the computer.
                    val modelsBySource = state.availableModels.filter { activeBotConversation == null || it.source != ModelInfo.ModelSource.WebHost }.groupBy { it.source }
                        .toSortedMap(compareBy { sourceOrder.indexOf(it).takeIf { i -> i >= 0 } ?: Int.MAX_VALUE })
                    if (activeBotConversation != null && modelsBySource.isNotEmpty())
                        ChatMenuHeading(choiceWords("botModel", "name" to activeBotConversation.botName.orEmpty()))
                    modelsBySource.forEach { (source, models) ->
                        val (icon, label) = when (source) {
                            ModelInfo.ModelSource.Cloud -> NolaIcons.Cloud to stringResource(R.string.chat_execution_cloud)
                            ModelInfo.ModelSource.Local -> NolaIcons.Phone to stringResource(R.string.models_local_models)
                            ModelInfo.ModelSource.WebHost -> NolaIcons.Host to stringResource(R.string.models_web_host)
                        }
                        // One group needs no name.
                        if (modelsBySource.size > 1) ChatMenuHeading(label)
                        models.forEach { model ->
                            val isSelected = model.selectionId == currentModel?.selectionId && model.source == currentModel.source
                            val option = if (source == ModelInfo.ModelSource.WebHost) {
                                Modifier.testTag("chat.modelPicker.webHost")
                            } else Modifier
                            DropdownMenuItem(
                                modifier = option.semantics { selected = isSelected },
                                leadingIcon = { ChatMenuMark(icon) },
                                text = {
                                    Column {
                                        Text(model.name, style = MaterialTheme.typography.bodyMedium)
                                        if (model.source == ModelInfo.ModelSource.WebHost && state.hybridDeviceToolsEnabled && state.hybridDeviceCapabilities.isNotEmpty())
                                            Text(stringResource(R.string.chat_execution_hybrid), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                },
                                trailingIcon = if (isSelected) ({ Icon(NolaIcons.Check, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary) }) else null,
                                onClick = { viewModel.setModel(model); showModelMenu = false },
                            )
                        }
                        if (source != modelsBySource.keys.last()) HorizontalDivider()
                    }
                    if (efforts.isNotEmpty() && state.availableModels.isNotEmpty()) HorizontalDivider()
                    thinking()
                    if (state.availableModels.isNotEmpty()) HorizontalDivider()
                    if (activeBotConversation != null) botSettings() else DropdownMenuItem(
                        modifier = Modifier.testTag("chat.modelPicker.manageHost"),
                        text = {
                            Text(stringResource(if (ModelInfo.ModelSource.WebHost in modelsBySource) {
                                R.string.chat_manage_host_connection
                            } else R.string.chat_setup_host), style = MaterialTheme.typography.bodyMedium)
                        },
                        leadingIcon = { ChatMenuMark(NolaIcons.Host) },
                        onClick = { showModelMenu = false; onOpenHost() },
                    )
                    DropdownMenuItem(
                        text = { Text(if (modelsBySource.isEmpty()) stringResource(R.string.chat_add_model_cta) else choiceWords("manageModels"), style = MaterialTheme.typography.bodyMedium) },
                        leadingIcon = { ChatMenuMark(if (modelsBySource.isEmpty()) NolaIcons.Plus else NolaIcons.Tune) },
                        onClick = { showModelMenu = false; onOpenModels() },
                    )
                }
            }

            if (hostTarget != null && !disconnected) {
                key(hostTarget) {
                    VerifyNodesStatusIndicator(hostTarget, viewModel, ::chooseHostConversation,
                        chooseComputer = if (handoff?.held != true) ({
                            chooseComputerConversation()
                            preferredComputer = hostTarget.hostId
                        }) else null,
                        replyRunning = state.processingState.isGenerating) {
                        hostSheetInitialTab = 0
                        showHostWorkspaceSheet = true
                    }
                }
            }

            Box {
                TopBarActionIconButton(stringResource(R.string.common_more), "chat.topbar.more", onClick = { showActions = true }) {
                    Icon(NolaIcons.More, stringResource(R.string.common_more), tint = MaterialTheme.colorScheme.onSurface)
                }
                NolaMenu(
                    showActions, { showActions = false },
                ) {
                    @Composable
                    fun Item(label: Int, icon: ImageVector, tag: String? = null, enabled: Boolean = true, onClick: () -> Unit) = DropdownMenuItem(
                        text = { Text(stringResource(label), style = MaterialTheme.typography.bodyMedium) },
                        leadingIcon = { Icon(icon, null, Modifier.size(18.dp)) },
                        modifier = tag?.let { Modifier.testTag(it) } ?: Modifier, enabled = enabled,
                        onClick = { showActions = false; onClick() },
                    )
                    fun inspect(target: ConversationInspector) {
                        if (target == ConversationInspector.Settings && inspector != target) viewModel.beginParameterEditing()
                        showContextSheetOpen = false
                        inspector = toggleInspector(inspector, target)
                    }

                    Item(R.string.chat_search_loaded_title, NolaIcons.Search, "chat.topbar.search") { showIMSearch = true }
                    state.conversationId?.let { activeConversationId ->
                        Item(R.string.chat_rename_conversation, NolaIcons.Edit, enabled = draftWritable) { renameTargetId = activeConversationId; renameDraft = conversationTitle }
                        Item(R.string.chat_v2_branch_conversation, NolaIcons.Nodes, "chat.v2.branch", draftWritable && !state.processingState.blocksInput) { viewModel.branchConversation() }
                    }
                    ChatMenuDivider()
                    Item(ConversationInspector.Progress.label, NolaConcepts.Tasks) { inspect(ConversationInspector.Progress) }
                    Item(ConversationInspector.Resources.label, NolaConcepts.Artifacts) { showContextSheet = ContextDisplayMode.Context; inspect(ConversationInspector.Resources) }
                    if (state.conversationId != null) Item(R.string.chat_v2_workspace_review, NolaIcons.Review, "chat.v2.workspace_review", presentationReady) { viewModel.openWorkspaceReview() }
                    ChatMenuDivider()
                    Item(R.string.chat_experts, NolaConcepts.Experts, "chat.experts.open", draftWritable && !preparingExpertPicker) { openExpertPicker() }
                    Item(R.string.context, NolaConcepts.Context, "chat.context.open", presentationReady) {
                        inspector = null; showContextSheet = ContextDisplayMode.Context; showContextSheetOpen = true
                    }
                    Item(R.string.chat_access_title, NolaConcepts.Permissions, "chat.topbar.access", presentationReady && !composerDrafts.initializing.value) { showAccess = true }
                    Item(ConversationInspector.Settings.label, NolaIcons.Tune) { inspect(ConversationInspector.Settings) }
                    if (isWebHostModel && handoff?.held != true && state.executionBackends.isNotEmpty()) {
                        ChatMenuDivider()
                        state.executionBackends.forEach { backend ->
                            DropdownMenuItem(
                                text = { Text(backend.displayName, style = MaterialTheme.typography.bodyMedium) },
                                leadingIcon = { Icon(NolaIcons.Chip, null, Modifier.size(18.dp)) },
                                trailingIcon = if (backend.id == state.currentExecutionBackend) ({ Icon(NolaIcons.Check, null, Modifier.size(16.dp)) }) else null,
                                onClick = { viewModel.selectExecutionBackend(backend.id); showActions = false },
                            )
                        }
                    }
                    val ownConversation = state.conversationId != null && state.taskChildOwner == null && state.expertContextOwner == null
                    if (ownConversation || handoff?.held != true) ChatMenuDivider()
                    if (ownConversation) {
                        Item(R.string.chat_btw_title, NolaIcons.Chat, "chat.btw.menu", presentationReady) { dismissNavigationKeyboard(); conversationTools.ask("") }
                        Item(R.string.chat_export_transcript, NolaIcons.Share, "chat.export.text", presentationReady && !conversationTools.exporting) { conversationTools.export() }
                        Item(R.string.chat_copy_session_id, NolaIcons.Copy, "chat.copy.id", presentationReady) { conversationTools.copy() }
                    }
                    if (handoff?.held != true) Item(R.string.handoff_choose, NolaIcons.Host, "chat.handoff.menu", !releasing) { chooseComputerConversation() }
                }
            }
        }

        if (handoff?.held == true) {
            HandoffBanner(displayComputerName) {
                returningChat = continuity.owns(state.conversationId.orEmpty())
                returnFromHandoff()
            }
        } else if (isWebHostModel && !disconnected) {
            val hostName = displayComputerName ?: stringResource(R.string.models_web_host)
            val online = state.hostOnline == true
            val statusColor = if (online) com.nola.ui.components.HostOnlineGreen else MaterialTheme.colorScheme.onSurfaceVariant
            Box(Modifier.fillMaxWidth().padding(top = 2.dp, bottom = 4.dp), contentAlignment = Alignment.Center) {
                Surface(
                    onClick = { hostSheetInitialTab = 0; showHostWorkspaceSheet = true },
                    shape = CircleShape, color = MaterialTheme.colorScheme.surfaceContainer,
                    modifier = Modifier.testTag("chat.host.status.pill"),
                ) {
                    Row(Modifier.padding(horizontal = 12.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(painterResource(R.drawable.nola_host), contentDescription = null, tint = statusColor, modifier = Modifier.size(14.dp))
                        Text(
                            text = if (online) "$hostName · ${stringResource(R.string.host_status_online)}"
                                else stringResource(R.string.models_web_host_checking),
                            style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium,
                            color = MaterialTheme.colorScheme.onSurface,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 220.dp),
                        )
                    }
                }
            }
        }

        if (showHostWorkspaceSheet && isWebHostModel) {
                val hostName = displayComputerName ?: stringResource(R.string.models_web_host)
                com.nola.ui.components.HostWorkspaceAndModelsSheet(
                    hostDisplayName = hostName, hostOnline = state.hostOnline == true, initialTab = hostSheetInitialTab,
                    currentWorkspaceRoot = state.hostWorkspaceRoot, isScratchWorkspace = state.hostWorkspaceIsScratch,
                    listing = state.hostWorkspaceListing, loading = state.hostWorkspaceLoading,
                    switching = state.hostWorkspaceSwitching, error = state.hostWorkspaceError,
                    hostModels = state.hostModels, hostDefaultModelName = state.hostDefaultModelName,
                    activeHostModelOverride = state.activeHostModelOverride, modelSwitching = state.hostModelSwitching,
                    executionBackends = if (handoff?.held == true) state.executionBackends.filter { it.id == state.currentExecutionBackend }
                        else state.executionBackends,
                    currentExecutionBackend = state.currentExecutionBackend,
                    selectedReasoningEffort = state.currentParameters.reasoningPreference ?: state.currentParameters.reasoningTier,
                    onSelectBackend = if (handoff?.held == true) null else viewModel::selectExecutionBackend,
                    onSelectReasoningEffort = viewModel::selectReasoningPreference,
                    onBrowse = viewModel::browseHostWorkspaceDirectories,
                    onChooseConversation = if (state.conversationId.isNullOrBlank()) ::chooseHostConversation else null,
                    onSelectWorkspace = if (state.conversationId.isNullOrBlank()) null else { path ->
                        viewModel.switchConversationHostWorkspace(path) { showHostWorkspaceSheet = false }
                    },
                    onSelectModel = { viewModel.switchConversationHostModel(it) { showHostWorkspaceSheet = false } },
                    onDismiss = { showHostWorkspaceSheet = false; viewModel.clearHostWorkspaceError() },
                )
        }

        if (!openingBookmark && awaitingHandoffHistory && state.processingState == ProcessingState.Error) {
            // Keep Return available, but never expose a new-chat editor over a failed read.
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                NolaEmptyState(
                    icon = NolaIcons.Error,
                    title = stringResource(R.string.handoff_history_unavailable),
                    message = state.hostConnectionErrorRes?.let { stringResource(it) },
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                ) {
                    TextButton(
                        onClick = { state.conversationId?.takeIf(continuity::owns)?.let(viewModel::loadConversation) },
                        modifier = Modifier.testTag("chat.handoff.retryHistory"),
                    ) { Text(stringResource(R.string.common_retry)) }
                }
            }
            return@Column
        }
        if (awaitingHandoffHistory || (!presentationReady && state.processingState == ProcessingState.BuildingContext)) {
            Box(Modifier.weight(1f).fillMaxWidth().testTag("chat.conversation.loading"), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    CircularProgressIndicator()
                    Text(stringResource(R.string.chat_loading_conversation), color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            // No draft can be edited before its configuration is ready. Avoid building
            // a disabled editor and its menus only to replace them on the next frame.
            return@Column
        }
        val appContext = context.applicationContext
        val artifactHostEntryPoint = remember(appContext) {
            dagger.hilt.android.EntryPointAccessors.fromApplication(
                appContext,
                ChatArtifactHostEntryPoint::class.java,
            )
        }
        val activeConvIdForImages = state.conversationId
        val isRemoteForImages = isWebHostModel || state.executionHostBinding != null
        val nolaImageLoader: NolaImageLoader = remember(appContext, activeConvIdForImages, isRemoteForImages, state.executionHostBinding) {
            { uri, artifactId ->
                val trimmed = uri.trim()
                if (trimmed.isEmpty()) null
                else readLocalImageBytes(appContext, trimmed, ARTIFACT_IMAGE_MAX_BYTES) ?: run {
                    val isRelativeApi = trimmed.startsWith("/api/", ignoreCase = true) || trimmed.startsWith("api/", ignoreCase = true)
                    val isHostLocalPath = trimmed.startsWith("file:", ignoreCase = true) || (trimmed.startsWith("/") && !isRelativeApi)
                    val isHttpUrl = trimmed.startsWith("http://", ignoreCase = true) || trimmed.startsWith("https://", ignoreCase = true)
                    val hostConfig = if (isRemoteForImages || isRelativeApi) {
                        activeConvIdForImages?.let { runCatching { viewModel.resolveConversationProgressHost(it) }.getOrNull() }
                            ?.let { Triple(it.hostBaseUrl, it.token, it.pinnedCertificateSha256) }
                            ?: runCatching { artifactHostEntryPoint.preferenceDataStore().webHostConfiguration() }.getOrNull()
                                ?.let { Triple(it.address, it.token, it.pin) }
                    } else null
                    val webHostApi = artifactHostEntryPoint.webHostApiService()
                    suspend fun fetchFromHost(pathOrUrl: String) = hostConfig?.let { (base, tok, pin) ->
                        runCatching { webHostApi.fetchArtifactBytes(base, tok, pathOrUrl, pin.takeIf { it.isNotBlank() }) }.getOrNull()
                    }
                    when {
                        hostConfig != null && isRelativeApi -> fetchFromHost(if (trimmed.startsWith("/")) trimmed else "/$trimmed")
                        hostConfig != null && isHostLocalPath && !activeConvIdForImages.isNullOrBlank() -> {
                            val artId = artifactId?.trim()?.takeIf { it.isNotEmpty() }
                                ?: trimmed.substringBefore('?').substringBefore('#').substringAfterLast('/').takeIf { it.isNotBlank() }
                            artId?.let {
                                val encConv = java.net.URLEncoder.encode(activeConvIdForImages, "UTF-8").replace("+", "%20")
                                val encArt = java.net.URLEncoder.encode(it, "UTF-8").replace("+", "%20")
                                fetchFromHost("/api/chat/conversations/$encConv/artifacts/$encArt")
                            }
                        }
                        hostConfig != null && isHttpUrl && runCatching {
                            val t = java.net.URI(trimmed); val b = java.net.URI(hostConfig.first)
                            t.host.equals(b.host, ignoreCase = true) && t.port == b.port
                        }.getOrDefault(false) -> fetchFromHost(trimmed)
                        isHttpUrl && com.nola.ui.components.openableToolUri(trimmed) != null -> kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            runCatching {
                                val conn = (java.net.URL(trimmed).openConnection() as? java.net.HttpURLConnection) ?: return@runCatching null
                                conn.connectTimeout = 5_000; conn.readTimeout = 10_000; conn.instanceFollowRedirects = false
                                try {
                                    if (conn.responseCode !in 200..299) return@runCatching null
                                    val ct = conn.contentType?.lowercase(java.util.Locale.ROOT).orEmpty()
                                    if (ct.isNotBlank() && !ct.startsWith("image/")) return@runCatching null
                                    val out = java.io.ByteArrayOutputStream(); val buf = ByteArray(8 * 1024); var total = 0
                                    conn.inputStream.use { input ->
                                        while (true) {
                                            val rem = ARTIFACT_IMAGE_MAX_BYTES - total
                                            if (rem <= 0) { if (input.read() >= 0) return@runCatching null; break }
                                            val n = input.read(buf, 0, minOf(buf.size, rem))
                                            if (n < 0) break; out.write(buf, 0, n); total += n
                                        }
                                    }
                                    out.toByteArray()
                                } finally { conn.disconnect() }
                            }.getOrNull()
                        }
                        else -> null
                    }
                }
            }
        }
        val nolaVideoLoader: NolaVideoLoader = remember(activeConvIdForImages, state.currentModel?.source, context) {
            { uriString, artifactId, mimeType ->
                val trimmed = uriString.trim()
                if (trimmed.isEmpty()) null
                else kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    val lower = trimmed.lowercase(java.util.Locale.ROOT)
                    val ext = when {
                        mimeType?.contains("webm", ignoreCase = true) == true || lower.substringBefore('?').endsWith(".webm") -> "webm"
                        mimeType?.contains("quicktime", ignoreCase = true) == true || lower.substringBefore('?').endsWith(".mov") -> "mov"
                        else -> "mp4"
                    }
                    val digest = java.security.MessageDigest.getInstance("SHA-256")
                        .digest("$trimmed|${activeConvIdForImages.orEmpty()}|${artifactId.orEmpty()}".toByteArray())
                        .joinToString("") { "%02x".format(it) }
                    val cacheFile = java.io.File(java.io.File(context.cacheDir, "video-artifacts").apply { mkdirs() }, "$digest.$ext")
                    if (cacheFile.isFile && cacheFile.length() > 0L) return@withContext cacheFile

                    if (trimmed.startsWith("content://", ignoreCase = true)) {
                        return@withContext runCatching {
                            context.contentResolver.openInputStream(android.net.Uri.parse(trimmed))?.use { saveVideo(it, cacheFile) }
                        }.getOrNull()
                    }
                    val isRelativeApi = trimmed.startsWith("/api/") || trimmed.startsWith("api/")
                    val isHttpUrl = lower.startsWith("http://") || lower.startsWith("https://")
                    val isHostLocalPath = !isHttpUrl && !isRelativeApi && !trimmed.startsWith("content://", true) &&
                        (trimmed.startsWith("/") || trimmed.startsWith("file:", true))
                    val hostConfig = if (isRemoteForImages || isRelativeApi) {
                        activeConvIdForImages?.let { runCatching { viewModel.resolveConversationProgressHost(it) }.getOrNull() }
                            ?.let { Triple(it.hostBaseUrl, it.token, it.pinnedCertificateSha256) }
                            ?: runCatching { artifactHostEntryPoint.preferenceDataStore().webHostConfiguration() }.getOrNull()
                                ?.let { Triple(it.address, it.token, it.pin) }
                    } else null
                    val webHostApi = artifactHostEntryPoint.webHostApiService()
                    suspend fun downloadFromHost(pathOrUrl: String) = hostConfig?.let { (base, tok, pin) ->
                        runCatching {
                            webHostApi.downloadArtifactToFile(base, tok, pathOrUrl, cacheFile, pin.takeIf { it.isNotBlank() })
                        }.getOrNull()
                    }
                    when {
                        hostConfig != null && isRelativeApi -> downloadFromHost(if (trimmed.startsWith("/")) trimmed else "/$trimmed")
                        hostConfig != null && isHostLocalPath && !activeConvIdForImages.isNullOrBlank() -> {
                            val artId = artifactId?.trim()?.takeIf { it.isNotEmpty() }
                                ?: trimmed.substringBefore('?').substringBefore('#').substringAfterLast('/').takeIf { it.isNotBlank() }
                            artId?.let {
                                val encConv = java.net.URLEncoder.encode(activeConvIdForImages, "UTF-8").replace("+", "%20")
                                val encArt = java.net.URLEncoder.encode(it, "UTF-8").replace("+", "%20")
                                downloadFromHost("/api/chat/conversations/$encConv/artifacts/$encArt")
                            }
                        }
                        hostConfig != null && isHttpUrl && runCatching {
                            val t = java.net.URI(trimmed); val b = java.net.URI(hostConfig.first)
                            t.host.equals(b.host, ignoreCase = true) && t.port == b.port
                        }.getOrDefault(false) -> downloadFromHost(trimmed)
                        isHttpUrl && com.nola.ui.components.openableToolUri(trimmed) != null -> runCatching {
                            val conn = (java.net.URL(trimmed).openConnection() as? java.net.HttpURLConnection) ?: return@runCatching null
                            conn.connectTimeout = 8_000; conn.readTimeout = 30_000; conn.instanceFollowRedirects = false
                            try {
                                if (conn.responseCode !in 200..299) return@runCatching null
                                conn.inputStream.use { saveVideo(it, cacheFile) }
                            } finally { conn.disconnect() }
                        }.getOrNull()
                        else -> null
                    }
                }
            }
        }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            androidx.compose.runtime.CompositionLocalProvider(
                LocalReplyViewportHeight provides maxHeight,
                LocalOpenOriginal provides openOriginal,
                LocalOpeningId provides pendingOriginal?.part?.attachmentId,
                LocalAndroidAttachmentPreview provides { req ->
                    inspectorPreview = req
                    inspector = ConversationInspector.Resources
                },
                LocalNolaImageLoader provides nolaImageLoader,
                LocalNolaVideoLoader provides nolaVideoLoader,
            ) {
            transcriptStates.SaveableStateProvider(pageOwner) {
            ChatTranscript(
            owner = pageOwner,
            activeBot = activeBotConversation,
            state = state,
            hostDisplayName = displayComputerName,
            openingConversation = opening != null,
            streamingState = viewModel.streamingState,
            onEarlierHistory = viewModel::loadEarlierHistory,
            onExpertMention = { mentionDetails = it },
            onResendEditedMessage = when {
                state.expertContextOwner != null -> null
                state.currentModel?.source == ModelInfo.ModelSource.WebHost -> { msg ->
                    v2EditTargetId = msg.id
                    v2EditDraft = visibleMessageDisplayText(msg)
                }
                else -> viewModel::beginMessageEdit
            },
            onRegenerateAssistantMessage = if (state.expertContextOwner == null && state.taskChildOwner == null) { assistantMsg ->
                val idx = state.messages.indexOfFirst { it.id == assistantMsg.id }
                // Never skip over an attachment-only question to regenerate an earlier turn.
                val precedingUser = if (idx > 0) {
                    state.messages.subList(0, idx).lastOrNull { it.role == ChatRole.user }
                } else null
                if (precedingUser != null) {
                    viewModel.regenerateFromUserMessage(precedingUser)
                }
            } else null,
            onQuoteMessage = quoteMessage,
            expertReplies = expertReplies,
            expertColors = expertColors,
            uiSurfaces = uiSurfaces,
            uiSurfaceFailure = if (hasForeignExpertMessage) stringResource(R.string.canonical_message_owner_error) else uiSurfaceFailure,
            onCancelQueuedUiAction = viewModel::cancelRejectedQueuedUiAction,
            onUiSubmit = { input ->
                viewModel.submitUiInteraction(input).also {
                    // It sent a message. The view goes there, as after the composer's button.
                    if (it is com.nola.ui.generative.UiSubmissionOutcome.Committed && input.interaction.action?.local == false) scrollToBottomNonce += 1
                }
            },
            onUiPreview = viewModel::previewUiSurface,
            onUiReadHistory = viewModel::loadUiSurfaceRevision,
            onUiRestore = viewModel::restoreUiInteraction,
            onUiAccepted = { receipt -> ++uiReadSequence; uiSurfaces = uiSurfaces.map {
                if (it.identity == receipt.snapshot.identity && receipt.snapshot.revision >= it.revision) receipt.snapshot else it
            } },
            modifier = Modifier.fillMaxSize(),
            onSuggestion = { prompt ->
                if (canMutateDraft() && state.expertContextOwner == null && state.taskChildOwner == null) {
                    composerDraft.insertSuggestion(prompt)
                    editor = TextFieldValue(composerDraft.text.value, TextRange(composerDraft.text.value.length))
                    composerDraft.caret = editor.selection.end
                    focusComposer()
                }
            },
            onOpenModels = onOpenModels,
            onOpenHost = { pairingHost = true },
            onChooseConfiguredModel = { showModelMenu = true },
            onMessageActions = { actionMessageId = it.presentationId },
            onResolveHostPermission = { request, allow, remember ->
                if (hasCurrentDraftScope()) viewModel.resolvePermission(request, allow, remember)
            },
            onAllowAlwaysHostPermission = { request ->
                if (hasCurrentDraftScope()) viewModel.resolvePermission(request, allow = true, rememberForConversation = false, allowAlways = true)
            },
            onResolveLocalPermission = viewModel::resolveLocalAgentPermission,
            onHostPermissionInstruction = { request, instruction ->
                if (hasCurrentDraftScope()) viewModel.provideHostPermissionInstruction(request, instruction)
            },
            onLocalPermissionInstruction = viewModel::provideLocalPermissionInstruction,
            onRespondV2UserQuestion = viewModel::respondToV2UserQuestion,
            onSubmitV2UiInteraction = { convId, interaction -> viewModel.submitV2UiInteraction(convId, interaction) },
            onDismissV2CompactionSummary = viewModel::dismissV2CompactionSummary,
            editingCurrentDraft = composerDraft.hasComposerContent,
            onEditAndRetry = if (state.error != null && draftWritable && !state.processingState.isGenerating &&
                state.expertContextOwner == null && state.taskChildOwner == null &&
                (composerDraft.hasComposerContent || retryMessage != null)) {
                {
                    if (canMutateDraft() && viewModel.dismissError(state)) {
                        if (!composerDraft.hasComposerContent && retryMessage?.meta?.get("nola.canonicalMessageID") != null &&
                            state.currentModel?.source != ModelInfo.ModelSource.WebHost) {
                            viewModel.beginMessageEdit(retryMessage)
                        } else if (!composerDraft.hasComposerContent && retryMessage != null &&
                            state.currentModel?.source == ModelInfo.ModelSource.WebHost && retryMessage.userAttachments().isNotEmpty()) {
                            v2EditTargetId = retryMessage.id
                            v2EditDraft = visibleMessageDisplayText(retryMessage)
                        } else {
                            composerDraft.restoreRetryTextIfEmpty(retryMessage?.text)
                            focusComposer()
                        }
                    }
                }
            } else null,
            onSwitchModel = {
                if (hasCurrentDraftScope()) {
                    if (state.availableModels.isEmpty()) onOpenModels() else showModelMenu = true
                }
            },
            onDismissError = { viewModel.dismissError(state) },
            onRefreshHost = if (state.currentModel?.source == ModelInfo.ModelSource.WebHost &&
                state.processingState == ProcessingState.AwaitingRecovery) state.conversationId?.let { id ->
                { viewModel.recheckHostTurn(id) }
            } else null,
            onStopHost = stopHostRun,
            onCompactionSourceRequested = viewModel::locateCompactionSource,
            onCompactionSourceConsumed = viewModel::consumeCompactionSourceTarget,
            onCancelTask = { taskId -> viewModel.cancelAgentTask(viewModel.composerDrafts.ownerKey(state.conversationId), taskId) },
            loadTaskDetail = viewModel::loadTaskChildDetail,
            onSendTaskGuidance = { taskId, message -> viewModel.sendAgentTaskGuidance(viewModel.composerDrafts.ownerKey(state.conversationId), taskId, message).await() },
            scrollToMessageId = pendingScrollToMessageId,
            onScrollToMessageConsumed = { pendingScrollToMessageId = null },
            scrollToBottomNonce = scrollToBottomNonce,
        )
            }
            }
            if (isOpeningConversation) {
                Box(
                    Modifier
                        .fillMaxSize()
                        .background(MaterialTheme.colorScheme.background.copy(alpha = 0.6f))
                        .testTag("chat.conversation.loading"),
                    contentAlignment = Alignment.Center,
                ) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        CircularProgressIndicator()
                        Text(stringResource(R.string.chat_loading_conversation), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }

        val dockBg = MaterialTheme.colorScheme.background
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(
                    androidx.compose.ui.graphics.Brush.verticalGradient(
                        0.0f to dockBg.copy(alpha = 0f),
                        0.22f to dockBg.copy(alpha = 0.94f),
                        1.0f to dockBg,
                    )
                )
                .imePadding()
        ) {
            Spacer(Modifier.height(4.dp))
            commandError?.let { ChatErrorInlineRow(message = it, onDismiss = { commandError = null }) }
            if (!disconnected && commandError == null) state.queueErrorRes?.let { error ->
                ChatErrorInlineRow(message = stringResource(error), onDismiss = { viewModel.dismissQueueError(state) })
            }
            slashCommandOutput?.let { result ->
                CommandResult(
                    result,
                    onExpand = {
                        dismissNavigationKeyboard()
                        slashCommandOutput = result.copy(expanded = true)
                    },
                    onDismiss = { slashCommandOutput = null },
                )
            }
            val permissionStatus = state.permissionApplicationStatus
            if (permissionStatus in setOf("saving", "pending", "failed")) {
                Row(Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(
                        onClick = { viewModel.beginParameterEditing(); inspector = ConversationInspector.Settings },
                        modifier = Modifier.weight(1f, fill = false).heightIn(min = 48.dp).testTag("chat.controls.permission"),
                    ) {
                        Column {
                            Text(permissionWords("mode.label") + ": " + permissionWords.mode(state.failedPermissionMode ?: state.permissionMode))
                            Text(stringResource(when (permissionStatus) {
                                "saving" -> R.string.chat_permission_state_saving
                                "failed" -> R.string.chat_permission_state_failed
                                else -> R.string.chat_permission_state_pending
                            }), style = MaterialTheme.typography.bodySmall,
                                color = if (permissionStatus == "failed") MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.testTag("chat.controls.permission.status"))
                        }
                    }
                    if (permissionStatus == "failed") {
                        TextButton(onClick = { viewModel.retrySavePermissionMode() }, modifier = Modifier.heightIn(min = 48.dp).testTag("chat.controls.permission.retry")) {
                            Text(stringResource(R.string.common_retry))
                        }
                    }
                }
            }
            if (commandsVisible) {
                ComposerCompletionPopup {
                    item(key = "command_header", contentType = "header") {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Box(
                                Modifier.size(20.dp).clip(RoundedCornerShape(NolaRadius.xs))
                                    .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.14f)),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text("/", style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.primary)
                            }
                            Text(
                                stringResource(R.string.chat_slash_commands),
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                            Text(
                                "${commandCandidates.size}",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        HorizontalDivider(thickness = 0.5.dp, color = NolaColors.hairlineBorder)
                    }
                    items(commandCandidates, key = { it.name }, contentType = { "command_candidate" }) { command ->
                        ComposerCompletionRow(
                            selected = commandCandidates.getOrNull(commandIndex) == command,
                            modifier = Modifier.testTag("chat.command.${command.name}"),
                            onClick = { completeCommand(command) },
                        ) {
                            Text("/${command.name}", fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                            Text(command.descriptions[commandLanguage], color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            Text(
                                if (command == ComposerCommand.btw || !command.needsArgument) "↵" else "Tab",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.78f),
                            )
                        }
                    }
                }
            }
            if (mentionsVisible) {
                ComposerCompletionPopup(state = mentionListState) {
                    if (mentionCandidates.isEmpty()) item(key = "mention_empty", contentType = "empty") { Text(stringResource(R.string.chat_no_matching_experts), Modifier.padding(12.dp)) }
                    items(mentionCandidates, key = { it.id }, contentType = { "mention_candidate" }) { expert ->
                        ComposerCompletionRow(
                            selected = mentionCandidates.getOrNull(mentionIndex)?.id == expert.id,
                            onClick = { selectMention(expert.id) },
                        ) {
                            Box(Modifier.size(32.dp).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceContainer), contentAlignment = Alignment.Center) {
                                Text(expert.shownName(expertLanguage).take(1).uppercase(), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                            }
                            Column(Modifier.weight(1f)) {
                                Text(expert.shownName(expertLanguage), maxLines = 1, overflow = TextOverflow.Ellipsis)
                                if (!mentionDetailsById[expert.id].isNullOrBlank()) Text(mentionDetailsById[expert.id].orEmpty(), style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            }
            if (inlineMentions.isNotEmpty() && (state.error != null || !attachmentMessage.isNullOrEmpty())) {
                TextButton(onClick = { if (canMutateDraft()) {
                    composerDraft.setContent(inputText, emptyList()); attachmentMessage = null
                } }) { Text(stringResource(R.string.expert_mention_plain)) }
            }
            if (state.expertContextOwner != null) {
                Text(stringResource(R.string.expert_child_read_only), Modifier.padding(horizontal = 20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                state.expertContextParentId?.let { parent -> TextButton(onClick = { viewModel.loadConversation(parent) }) { Text(stringResource(R.string.chat_task_return_parent)) } }
            } else if (state.taskChildOwner != null) {
                TextButton(onClick = { state.taskChildOwner?.let { viewModel.loadConversation(it.parentConversationId) } }) {
                    Text(stringResource(R.string.chat_task_return_parent))
                }
            } else key(composerDraft) {
                val queueScope = rememberCoroutineScope()
                if (disconnected) {
                    key(state.conversationId, state.currentModel?.id, state.pairedHostIdentity) {
                        HostConnectionNotice(state, queueScope, { viewModel.reconnectHost(state) }, onOpenHost)
                    }
                }
                val queuedMessages = state.queuedMessages
                val queueTarget = state.queueTargetRunId
                fun queueAction(block: suspend (String) -> Unit) {
                    val id = state.conversationId ?: return
                    if (disconnected || queueBusy || pendingCommand) return
                    queueBusy = true
                    queueScope.launch {
                        try { block(id) } finally { queueBusy = false }
                    }
                }

                // A handoff may target a different computer from the phone's default.
                // Otherwise the persistent status row already names this destination.
                val hostPlaceholder = if (isWebHostModel && displayComputerName != null &&
                    (handoff?.held == true || disconnected)) {
                    stringResource(R.string.chat_ask_host_placeholder, displayComputerName)
                } else null
                ChatComposerBar(
                modifier = Modifier
                    .widthIn(max = ChatColumnMaxWidth)
                    .align(Alignment.CenterHorizontally),
                placeholderText = hostPlaceholder,
                onToggleSlashCommands = null,
                isSlashCommandsVisible = false,
                queuedMessages = queuedMessages,
                queueInterrupts = !queueTarget.isNullOrEmpty(),
                queueBusy = queueBusy || pendingCommand,
                queueTextOnlyHint = queueTextOnlyHint,
                onSideQuestion = if (!composerDraft.sideQuestion || hasQueueExtras() || !draftWritable ||
                    disconnected || pendingCommand || queueBusy || state.permissionBlocksSubmission) null else {
                    { if (composerDraft.sideQuestion) executeCommand() }
                },
                onQueueMessage = if (state.conversationId == null || state.permissionBlocksSubmission || !draftWritable || hasQueueExtras()) null else { ->
                    val original = inputText
                    val revision = composerDrafts.editRevision(state.conversationId)
                    if (original.isNotBlank() && !composerDraft.sideQuestion && canMutateDraft() && !hasQueueExtras()) queueAction { id ->
                        val result = viewModel.enqueueQueuedMessage(id, original.trim())
                        if (result != null && viewModel.uiState.value.conversationId == id && canClearQueuedText(original, revision)) {
                            applyEdit(MentionEdit(TextFieldValue(""), emptyList()))
                        }
                    }
                },
                onSteerQueuedNow = if (state.permissionBlocksSubmission || queueTarget == null) null else { item ->
                    queueAction { id ->
                        val result = viewModel.steerQueuedMessageNow(id, item.id, queueTarget) ?: return@queueAction
                        val response = state.activeResponseId.takeIf { state.processingState.isGenerating }
                        if (result.item?.id == item.id) viewModel.sendSteeredMessage(id, response, result)
                    }
                },
                onRemoveQueued = { item ->
                    val revision = composerDrafts.editRevision(state.conversationId)
                    queueAction { id ->
                        val result = viewModel.removeQueuedMessage(id, item.id)
                        if (result?.removed == true && viewModel.uiState.value.conversationId == id && canClearQueuedText("", revision)) {
                            applyEdit(MentionEdit(TextFieldValue(item.content, TextRange(item.content.length)), emptyList()))
                        }
                    }
                },
                topToolbar = {
                    val isExternalRuntime = state.currentExecutionBackend != "nola"
                    val runtimeAccent = externalAgentAccent(state.currentExecutionBackend)
                    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (isWebHostModel) {
                            ComposerToolbarPill(
                                label = if (isExternalRuntime) activeHostModelLabel else stringResource(R.string.models_title),
                                labelColor = if (isExternalRuntime) runtimeAccent else MaterialTheme.colorScheme.onSurface,
                                showChevron = true,
                                modifier = Modifier.testTag("chat.composer.runtime.pill"),
                                onClick = { hostSheetInitialTab = 1; showHostWorkspaceSheet = true },
                                leading = {
                                    if (isExternalRuntime) Box(Modifier.size(6.dp).clip(CircleShape).background(runtimeAccent))
                                    else Icon(painterResource(R.drawable.nola_models), null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp))
                                },
                            )
                        }
                        if (isWebHostModel && !disconnected) {
                            val wsFallback = stringResource(if (state.hostWorkspaceIsScratch) R.string.host_workspace_sandbox_badge else R.string.host_workspace_pill_default)
                            ComposerToolbarPill(
                                label = com.nola.ui.components.hostWorkspaceCompactPath(state.hostWorkspaceRoot, wsFallback),
                                showChevron = true, modifier = Modifier.testTag("chat.host.workspace.pill"),
                                onClick = { hostSheetInitialTab = 0; showHostWorkspaceSheet = true },
                                leading = { Icon(painterResource(R.drawable.nola_folder), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp)) },
                            )
                        }
                        val dispatched = remember(state.hostTaskList, state.coreTaskProjection) {
                            openDispatch((state.hostTaskList?.projection ?: state.coreTaskProjection).orderedTasks)
                        }
                        if (dispatched != null) {
                            val title = stringResource(R.string.dispatch_title)
                            ComposerToolbarPill(
                                label = "$title ${dispatched.count ?: dispatched.status}",
                                maxLabelWidth = androidx.compose.ui.unit.Dp.Unspecified,
                                modifier = Modifier.testTag("chat.composer.dispatch"),
                                onClick = { inspector = ConversationInspector.Progress },
                                leading = { Box(Modifier.size(6.dp).clip(CircleShape).background(dispatchTone(dispatched.tone))) },
                            )
                        }
                        if (state.hostGoalInProgress) {
                            ComposerToolbarPill(
                                label = stringResource(R.string.inspector_progress), labelColor = MaterialTheme.colorScheme.onPrimaryContainer,
                                containerColor = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f),
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.35f)),
                                maxLabelWidth = androidx.compose.ui.unit.Dp.Unspecified,
                                modifier = Modifier.heightIn(min = 44.dp).testTag("chat.composer.goalProgress"),
                                onClick = { inspector = ConversationInspector.Progress },
                                leading = { Icon(painterResource(R.drawable.nola_goal), contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(14.dp)) },
                            )
                        }
                    }
                },
                permissionControl = {
                    var showPermissionModeMenu by remember { mutableStateOf(false) }
                    Box {
                        val permLabel = permissionWords.mode(state.permissionMode)
                        ConversationAccessMenu(
                            model = viewModel,
                            owner = if (state.executionHostBinding == null) viewModel.toolsetOwner(state.conversationId) else null,
                            enabled = !state.processingState.blocksInput,
                            expanded = showPermissionModeMenu,
                            permissionSaving = state.permissionSaving,
                            onOpen = { showPermissionModeMenu = true },
                            permissionIcon = {
                                Icon(
                                    imageVector = when (state.permissionMode) {
                                        com.nola.core.AndroidAgentPermissionMode.Cautious -> NolaIcons.Lock
                                        com.nola.core.AndroidAgentPermissionMode.AllowAll -> NolaIcons.Warning
                                        com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto -> NolaIcons.Shield
                                    },
                                    contentDescription = permissionWords("mode.label") + ", " + permLabel,
                                    tint = when {
                                        state.permissionSaveFailed -> MaterialTheme.colorScheme.error
                                        state.permissionSaving -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f)
                                        state.permissionMode == com.nola.core.AndroidAgentPermissionMode.AllowAll -> MaterialTheme.colorScheme.error
                                        else -> MaterialTheme.colorScheme.onSurfaceVariant
                                    },
                                    modifier = Modifier.size(19.dp),
                                )
                            },
                            onDismissRequest = { showPermissionModeMenu = false },
                        ) {
                            Text(
                                permissionWords("mode.label"),
                                modifier = Modifier.padding(12.dp),
                                style = MaterialTheme.typography.labelMedium,
                            )
                            com.nola.core.AndroidAgentPermissionMode.entries.forEach { mode ->
                                DropdownMenuItem(
                                    text = { Text(permissionWords.mode(mode)) },
                                    trailingIcon = {
                                        if (state.permissionMode == mode) {
                                            Icon(NolaIcons.Check, contentDescription = null)
                                        }
                                    },
                                    enabled = !state.permissionSaving,
                                    onClick = {
                                        showPermissionModeMenu = false
                                        viewModel.selectPermissionMode(mode)
                                    },
                                    modifier = Modifier.testTag("chat.permissionMode.${mode.wireValue}"),
                                )
                            }
                        }
                    }
                },
                modelControl = {},
                inputText = inputText,
                draftWritable = draftWritable,
                onInputChange = {},
                editorFocus = composerFocus,
                controlledEditor = editorValue,
                inlineMentions = inlineMentions,
                onEditorChange = { next ->
                    if (canMutateDraft()) {
                        val inserted = if (editorValue.text != next.text) {
                            extractInsertedTextDelta(editorValue.text, next.text)
                        } else null
                        if (inserted != null && shouldConvertPastedTextToFile(inserted)) {
                            importPastedTextAttachment(inserted)
                        } else {
                            val updated = editExpertText(editorValue, next, inlineMentions)
                            if (editorValue.text != next.text) {
                                undoMention = if (updated.mentions != inlineMentions) MentionEdit(editorValue, inlineMentions) to updated else null
                                mentionDismissed = null; commandDismissed = null; commandError = null
                            }
                            applyEdit(updated)
                        }
                    }
                },
                undoMention = {
                    val step = undoMention
                    if (step != null && canMutateDraft() && step.second.value.text == inputText && step.second.mentions == inlineMentions) {
                        applyEdit(step.first); undoMention = null; true
                    } else false
                },
                onFocusChange = { mentionFocused = it },
                onMentionKey = { key ->
                    if (!canMutateDraft()) false else if (commandsVisible && (commandCandidates.isNotEmpty() || key == Key.Escape)) when (key) {
                        Key.Escape -> { commandDismissed = inputText; true }
                        Key.Enter -> {
                            val exact = ComposerCommand.parse(inputText)?.first
                            if (exact != null) {
                                executeCommand()
                            } else {
                                commandCandidates.getOrNull(commandIndex)?.let { completeCommand(it, executeIfNoArg = true) }
                            }
                            true
                        }
                        Key.Tab -> { commandCandidates.getOrNull(commandIndex)?.let { completeCommand(it, executeIfNoArg = false) }; true }
                        Key.DirectionUp, Key.DirectionDown -> {
                            commandIndex = (commandIndex + (if (key == Key.DirectionUp) -1 else 1) + commandCandidates.size) % commandCandidates.size
                            true
                        }
                        else -> false
                    } else if (!mentionsVisible || (mentionCandidates.isEmpty() && key != Key.Escape)) false else when (key) {
                        Key.Escape -> { mentionDismissed = inputText; true }
                        Key.Enter, Key.Tab -> { mentionCandidates.getOrNull(mentionIndex)?.let { selectMention(it.id) }; true }
                        Key.DirectionUp, Key.DirectionDown -> {
                            if (mentionCandidates.isNotEmpty()) mentionIndex = (mentionIndex +
                                (if (key == Key.DirectionUp) -1 else 1) + mentionCandidates.size) % mentionCandidates.size
                            true
                        }
                        else -> false
                    }
                },
                attachments = attachments,
                attachmentMessage = composerDrafts.initializationError.value ?: composerDraft.persistenceError.value
                    ?: attachmentMessage,
                isImportingAttachments = isImportingAttachments || composerDraft.loading.value || composerDrafts.initializing.value,
                enabled = !preparingExpertPicker && !state.processingState.blocksInput && !state.executionTeardownPending && !state.permissionBlocksSubmission && !composerDrafts.initializing.value,
                awaitingAnswer = state.userQuestionQueue.isNotEmpty(),
                isGenerating = stopHostRun != null || (presentationReady && state.hasReplyToStop),
                onAttach = {
                    if (canMutateDraft() && !isImportingAttachments) {
                        composerDrafts.beginPicker(state.conversationId)
                        attachmentPicker.launch(arrayOf("*/*"))
                    }
                },
                onAttachPhotos = {
                    if (canMutateDraft() && !isImportingAttachments) {
                        composerDrafts.beginPicker(state.conversationId)
                        photoPicker.launch(
                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                        )
                    }
                },
                onPasteAttachments = pasteAttachments@ { clip ->
                    if (!canMutateDraft()) return@pasteAttachments false
                    val clipboard = context.getSystemService(android.content.Context.CLIPBOARD_SERVICE)
                        as android.content.ClipboardManager
                    val contents = clip ?: clipboard.primaryClip
                    val uris = attachmentUrisFromClip(contents)
                    if (uris.isNotEmpty()) {
                        importAttachmentUris(uris); true
                    } else if (contents != null && contents.itemCount > 0 && (0 until contents.itemCount).all { contents.getItemAt(it).text != null }) {
                        val pasted = (0 until contents.itemCount).joinToString("\n") { contents.getItemAt(it).text.toString() }
                        if (shouldConvertPastedTextToFile(pasted)) {
                            importPastedTextAttachment(pasted)
                            true
                        } else {
                            val start = editorValue.selection.min
                            val end = editorValue.selection.max
                            val text = inputText.replaceRange(start, end, pasted)
                            val kept = inlineMentions.mapNotNull { ref -> when {
                                ref.end <= start -> ref
                                ref.start >= end -> ref.copy(start = ref.start + pasted.length - (end - start))
                                else -> null
                            } }
                            applyEdit(MentionEdit(TextFieldValue(text, TextRange(start + pasted.length)), kept))
                            mentionDismissed = text
                            undoMention = null
                            true
                        }
                    } else false
                },
                onRemoveAttachment = { id -> if (canMutateDraft()) attachments = attachments.filterNot { it.id == id } },
                onSendOrStop = sendOrStop@ {
                    if (stopHostRun != null) {
                        stopHostRun()
                        return@sendOrStop
                    }
                    val canStopGeneration = presentationReady && state.hasReplyToStop
                    if (canStopGeneration) {
                        if (!hasCurrentDraftScope()) return@sendOrStop
                        viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
                        return@sendOrStop
                    }
                    if (!hasCurrentDraftScope()) return@sendOrStop
                    // Stopping an exact active owner must remain available even
                    // when a separate draft cannot currently be persisted.
                    if (!state.processingState.isGenerating && !canMutateDraft()) return@sendOrStop
                    Log.d("NolaAgentProtocol", "ui_send_tapped processing=${state.processingState} " +
                            "permission_saving=${state.permissionSaving} permission_failed=${state.permissionSaveFailed} importing=$isImportingAttachments")
                    if (state.processingState.isGenerating) {
                        viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
                    } else if (composerDraft.sideQuestion) {
                        if (!disconnected && !queueBusy && !state.permissionBlocksSubmission) executeCommand()
                    } else if (attachments.isEmpty() && mentionOnly(inputText, inlineMentions)) {
                        attachmentMessage = context.getString(R.string.expert_mention_needs_text)
                    } else if (state.currentModel == null) {
                        showModelMenu = true
                    } else if (!state.processingState.blocksInput && !state.permissionBlocksSubmission) {
                        submitCurrentMessage()
                    }
                }
            ) }
        }
    }
    }

    // Folding or opening the screen keeps the chat in which the person writes or waits for a reply, and its keyboard.
    var wasDualPane by rememberSaveable { mutableStateOf(dualPane) }
    val writing = remember(dualPane) { mentionFocused }
    LaunchedEffect(dualPane) {
        if (wasDualPane == dualPane) return@LaunchedEffect
        wasDualPane = dualPane
        if (!dualPane && showConversations && (writing || composerDraft.hasComposerContent || state.processingState.isGenerating)) setShowConversations(false)
        // The chat slides in where the list stood, so its editor can take some frames to appear.
        if (writing) for (frame in 1..60) {
            androidx.compose.runtime.withFrameNanos { }
            if (runCatching { focusComposer() }.isSuccess) break
        }
    }
    // One page for both layouts, so that its keyboard, selection and scroll position stay.
    val latestChatPane by rememberUpdatedState(activeChatPane)
    val chatPane = remember { movableContentOf { latestChatPane() } }

    if (dualPane) {
        NolaTwoPanes("chat.foldable.dualPane", list = conversationListPane) {
            if (handoff == null || handoff.blocked) {
                HandoffShield(handoff, ::returnFromHandoff) {
                    chooseComputerConversation()
                    preferredComputer = handoff?.sourceHostId
                }
            } else {
                chatPane()
            }
        }
    } else {
        navigationTransition.AnimatedContent(modifier = Modifier.fillMaxSize(), transitionSpec = {
            val movement = tween<androidx.compose.ui.unit.IntOffset>(260, easing = FastOutSlowInEasing)
            val transition = if (targetState) (slideInHorizontally(movement, initialOffsetX = { -it * navigationDirection / 8 }) + fadeIn(tween(160))) togetherWith
                slideOutHorizontally(movement, targetOffsetX = { it * navigationDirection })
            else slideInHorizontally(movement, initialOffsetX = { it * navigationDirection }) togetherWith
                (slideOutHorizontally(movement, targetOffsetX = { -it * navigationDirection / 8 }) + fadeOut(tween(160)))
            transition.using(null)
        }) { showingList ->
            if (showingList) {
                conversationListPane()
            } else if (handoff == null || handoff.blocked) {
                HandoffShield(handoff, ::returnToDirectory) {
                    chooseComputerConversation()
                    preferredComputer = handoff?.sourceHostId
                }
            } else {
                chatPane()
            }
        }
    }

    actionMessage?.let { message ->
        val displayText = visibleMessageDisplayText(message)
        if (displayText.isBlank()) return@let
        ChatMessageActionSheet(
            message = message, displayText = displayText, onDismiss = { actionMessageId = null },
            onCopy = {
                if (context.copyReaderText(displayText, context.getString(R.string.chat_message_actions_title))) {
                    actionMessageId = null
                }
            },
            onQuote = quoteMessage?.let { quote -> { actionMessageId = null; quote(displayText) } },
            onSaveLearning = if (message.role == ChatRole.assistant && !state.processingState.isGenerating) {
                { statement, appliesToFuture ->
                    val appContext = context.applicationContext
                    scope.launch(kotlinx.coroutines.Dispatchers.IO) {
                        try { recordLearningFeedback(PersonalIntelligenceCore.from(appContext), message, statement, appliesToFuture) }
                        catch (c: kotlinx.coroutines.CancellationException) { throw c }
                        catch (e: Exception) {
                            val detail = e.localizedMessage?.takeIf { it.isNotBlank() } ?: e.javaClass.simpleName
                            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) {
                                android.widget.Toast.makeText(appContext, appContext.getString(R.string.chat_save_failed_detail, detail), android.widget.Toast.LENGTH_LONG).show()
                            }
                        }
                    }
                    if (appliesToFuture) intelligenceViewModel.saveEntry(IntelligenceEntryKind.Preference, null, statement)
                    actionMessageId = null
                }
            } else null,
        )
    }

    v2EditTarget?.let { target ->
        var submitting by remember(target.id) { mutableStateOf(false) }
        NolaAlertDialog(
            modifier = Modifier.imePadding().dismissImeOnBlankTap(),
            onDismissRequest = { if (!submitting) v2EditTargetId = null },
            title = { Text(stringResource(R.string.chat_edit_resend)) },
            text = {
                NolaTextField(
                    value = v2EditDraft, onValueChange = { v2EditDraft = it }, enabled = !submitting,
                    supportingText = state.error?.let { msg -> { Text(msg) } }, minLines = 2, maxLines = 8,
                    modifier = Modifier.fillMaxWidth().testTag("chat.v2.edit.input"),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = !submitting && v2EditDraft.isNotBlank() && !state.processingState.blocksInput,
                    onClick = {
                        if (!submitting) {
                            submitting = true
                            scope.launch { try { if (viewModel.truncateAndResendV2Message(target, v2EditDraft)) v2EditTargetId = null } finally { submitting = false } }
                        }
                    },
                ) { Text(stringResource(R.string.chat_edit_resend)) }
            },
            dismissButton = { TextButton(enabled = !submitting, onClick = { v2EditTargetId = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    state.v2WorkspaceReview?.let { V2WorkspaceReviewSheet(it, viewModel::openWorkspaceReview, viewModel::dismissWorkspaceReview) }
}


@Composable
internal fun ChatTranscript(
    state: ChatUiState,
    activeBot: com.nola.domain.model.Conversation? = null,
    hostDisplayName: String? = state.hostDisplayName,
    streamingState: kotlinx.coroutines.flow.StateFlow<StreamingTurnState>? = null,
    expertReplies: Map<String, List<ChatViewModel.ConversationExpertReply>> = emptyMap(),
    expertColors: Map<String, String?> = emptyMap(),
    uiSurfaces: List<com.nola.data.local.UiSnapshot> = emptyList(),
    uiSurfaceFailure: String? = null,
    onUiSubmit: (suspend (com.nola.data.local.UiSubmission) -> com.nola.ui.generative.UiSubmissionOutcome)? = null,
    onCancelQueuedUiAction: () -> Unit = {},
    onUiAccepted: (com.nola.data.local.UiInteractionReceipt) -> Unit = {},
    onUiRestore: suspend (com.nola.data.local.UiSurfaceIdentity) -> com.nola.data.local.UiSubmission? = { null },
    onUiPreview: (suspend (com.nola.data.local.UiPreviewInput) -> com.nola.data.local.UiPreview)? = null,
    onUiReadHistory: suspend (com.nola.data.local.UiSurfaceRevisionRef) -> com.nola.data.local.UiSnapshot? = { null },
    modifier: Modifier = Modifier,
    onSuggestion: (String) -> Unit = {},
    onOpenModels: () -> Unit = {},
    onOpenHost: () -> Unit = onOpenModels,
    onChooseConfiguredModel: () -> Unit = onOpenModels,
    onMessageActions: ((ConversationMessage) -> Unit)? = null,
    onResolveHostPermission: (String, Boolean, Boolean) -> Unit = { _, _, _ -> },
    onAllowAlwaysHostPermission: ((String) -> Unit)? = null,
    onResolveLocalPermission: (String, Boolean, Boolean) -> Unit = { _, _, _ -> },
    onHostPermissionInstruction: (String, String) -> Unit = { _, _ -> },
    onLocalPermissionInstruction: (String, String) -> Unit = { _, _ -> },
    onRespondV2UserQuestion: (String, String?) -> Unit = { _, _ -> },
    onSubmitV2UiInteraction: (suspend (String, kotlinx.serialization.json.JsonObject) -> kotlinx.serialization.json.JsonObject)? = null,
    onDismissV2CompactionSummary: () -> Unit = {},
    editingCurrentDraft: Boolean = false,
    onEditAndRetry: (() -> Unit)? = null,
    onSwitchModel: () -> Unit = {},
    onDismissError: () -> Unit = {},
    onRefreshHost: (() -> Unit)? = null,
    onStopHost: (() -> Unit)? = null,
    onEarlierHistory: (suspend () -> Unit)? = null,
    onCompactionSourceRequested: (CompactionSourceNavigator.Request) -> Unit = {},
    onCompactionSourceConsumed: (Long) -> Unit = {},
    onCancelTask: (String) -> Unit = {},
    loadTaskDetail: (suspend (AgentCoreTaskHandle, String, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)? = null,
    onSendTaskGuidance: suspend (String, String) -> Boolean = { _, _ -> false },
    onResendEditedMessage: ((ConversationMessage) -> Unit)? = null,
    onRegenerateAssistantMessage: ((ConversationMessage) -> Unit)? = null,
    onQuoteMessage: ((String) -> Unit)? = null,
    onExpertMention: ((InlineExpertMention) -> Unit)? = null,
    scrollToMessageId: String? = null,
    onScrollToMessageConsumed: () -> Unit = {},
    scrollToBottomNonce: Int = 0,
    openingConversation: Boolean = false,
    owner: String = state.conversationId ?: "new-conversation",
) {
    val uiEntryUnavailable = stringResource(R.string.chat_ui_entry_unavailable)
    val effectiveOnUiSubmit: suspend (com.nola.data.local.UiSubmission) -> com.nola.ui.generative.UiSubmissionOutcome =
        onUiSubmit ?: { com.nola.ui.generative.UiSubmissionOutcome.Rejected(uiEntryUnavailable) }
    val timelineMessages = remember(
        state.messages, state.activeResponseId, state.journalResponse,
        state.processingState, state.currentResponse, state.thinking,
        state.toolEvents, state.activeResponseStartedAt, state.replyProgress,
    ) { state.timelineMessages() }
    val currentTimelineIds = remember(timelineMessages) { timelineMessages.map { it.id } }
    var knownTimelineIds by remember(owner) { mutableStateOf<List<String>?>(null) }
    val appendedMessageIds = ChatTimelineMotionPolicy.appendedMessageIds(knownTimelineIds, currentTimelineIds)
    LaunchedEffect(currentTimelineIds) {
        if (knownTimelineIds != currentTimelineIds) knownTimelineIds = currentTimelineIds
    }
    // orderedRuns/orderedTasks materialize their full projection. Build the
    // owner index once per authoritative projection so each visible message
    // does an O(1) lookup while answer text is streaming.
    val taskHandlesById = remember(state.coreTaskProjection) {
        state.coreTaskProjection.orderedTasks.associateBy { it.id }
    }
    val showEarlierHistory = onEarlierHistory != null && state.hasMoreHistory && state.historyBeforeOrdinal != null
    val rows = TranscriptLayout(state, timelineMessages.size, showEarlierHistory, uiSurfaceFailure != null)
    // Keep LazyListState stable across the empty -> first-message transition so sending
    // the first prompt in a new conversation never tears down list/coroutine state.
    val listState = key(owner) {
        rememberLazyListState(initialFirstVisibleItemIndex = rows.tailIndex)
    }
    // Only reader navigation survives a switch. A fast reply can pause the
    // current view, but its old pixel offset is stale when the chat opens again.
    var followsLatest by com.nola.ui.components.rememberSaveableFor(owner) { mutableStateOf(true) }
    var holdingReply by remember(owner) { mutableStateOf(false) }
    val replyHold = remember(owner) { ReplyHold() }
    var reviewingPermission by remember(listState) { mutableStateOf(false) }
    var userScrollSession by remember(listState) { mutableStateOf(false) }
    var hydratedInitialTail by remember(owner) { mutableStateOf(false) }
    LaunchedEffect(owner, openingConversation, timelineMessages.isNotEmpty()) {
        if (!hydratedInitialTail && !openingConversation && timelineMessages.isNotEmpty()) {
            hydratedInitialTail = true
            if (followsLatest && !userScrollSession && !reviewingPermission &&
                scrollToMessageId == null && state.compactionSourceTargetId == null
            ) listState.scrollToItem(rows.tailIndex)
        }
    }
    val density = LocalDensity.current
    val permissionNavigation = rows.permission
    val currentPermissionNavigation by rememberUpdatedState(permissionNavigation)
    val permissionScope = rememberCoroutineScope()

    // Keep the load alive when its header leaves composition. Both tapping
    // and scrolling to the top use the same request and viewport anchor.
    val historyScope = key(listState) { rememberCoroutineScope() }
    var loadingEarlier by remember(listState) { mutableStateOf(false) }
    var pendingAnchor by remember(listState) { mutableStateOf<ChatTimelineMotionPolicy.ItemKey?>(null) }
    val canLoadEarlier = showEarlierHistory && !openingConversation && !state.processingState.isGenerating &&
        state.compactionSourceStatus != CompactionSourceStatus.Loading
    val loadEarlier by rememberUpdatedState<() -> Unit> {
        if (canLoadEarlier && !loadingEarlier) {
            followsLatest = false
            loadingEarlier = true
            pendingAnchor = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.index == rows.headerCount }
                ?.key as? ChatTimelineMotionPolicy.ItemKey
            historyScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                try {
                    onEarlierHistory()
                } finally {
                    loadingEarlier = false
                }
            }
        }
    }
    LaunchedEffect(listState, showEarlierHistory) {
        if (!showEarlierHistory) return@LaunchedEffect
        // LazyColumn also composes offscreen rows for prefetch. Only a
        // visible header after the reader stops scrolling requests a page.
        snapshotFlow {
            !followsLatest && !userScrollSession && !listState.isScrollInProgress &&
                listState.layoutInfo.run {
                    visibleItemsInfo.any { it.key == "chat.history.loadEarlier" &&
                        it.offset + it.size > viewportStartOffset && it.offset < viewportEndOffset }
                }
        }.collect { visible -> if (visible) loadEarlier() }
    }
    val anchor = pendingAnchor
    if (anchor != null && timelineMessages.firstOrNull()?.presentationId != anchor.messageId) {
        // When the header is first, LazyColumn would anchor that header
        // instead of the first message. Preserve the message's pixel offset.
        SideEffect {
            val row = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == anchor }
            if (row != null && !listState.isScrollInProgress && !userScrollSession && !followsLatest) {
                val index = timelineMessages.indexOfFirst { it.presentationId == anchor.messageId }
                if (index > 0) listState.requestScrollToItem(rows.headerCount + index, -row.offset)
            }
            pendingAnchor = null
        }
    }

    fun rowsBelow(layout: androidx.compose.foundation.lazy.LazyListLayoutInfo) =
        layout.totalItemsCount - 1 - (layout.visibleItemsInfo.lastOrNull()?.index ?: -1)

    suspend fun scrollToLatestContent(animated: Boolean) {
        val lastIndex = listState.layoutInfo.totalItemsCount - 1
        if (lastIndex < 0) return
        if (animated) {
            listState.animateScrollToItem(lastIndex)
        } else {
            listState.scrollToItem(lastIndex)
        }
    }

    LaunchedEffect(scrollToBottomNonce) {
        if (scrollToBottomNonce > 0) {
            replyHold.expectReply()
            holdingReply = false
            followsLatest = true
            userScrollSession = false
            reviewingPermission = false
            // A reader at the end glides on to the new question below. From further away the view goes there first.
            if (rowsBelow(listState.layoutInfo) > NEW_ROWS) scrollToLatestContent(animated = true)
        }
    }

    // Drag events cannot be conflated with a layout snapshot. Stop following
    // as soon as the pointer takes ownership, before its first scroll delta.
    LaunchedEffect(scrollToMessageId) {
        val targetId = scrollToMessageId ?: return@LaunchedEffect
        val resolvedId = if (timelineMessages.any { it.id == targetId }) targetId
        else expertReplies.entries.firstOrNull { (_, replies) -> replies.any { it.message?.id == targetId } }?.key
        val msgIndex = resolvedId?.let { id -> timelineMessages.indexOfFirst { it.id == id } } ?: -1
        if (msgIndex >= 0) {
            followsLatest = false
            val targetIndex = rows.headerCount + msgIndex
            listState.animateScrollToItem(targetIndex)
        }
        onScrollToMessageConsumed()
    }
    LaunchedEffect(listState.interactionSource) {
        listState.interactionSource.interactions.collect { interaction ->
            if (interaction is androidx.compose.foundation.interaction.DragInteraction.Start) {
                userScrollSession = true
                pendingAnchor = null
                holdingReply = false
                followsLatest = false
                reviewingPermission = false
            } else if (interaction is androidx.compose.foundation.interaction.DragInteraction.Cancel ||
                (interaction is androidx.compose.foundation.interaction.DragInteraction.Stop && !listState.isScrollInProgress)) {
                userScrollSession = false
            }
        }
    }

    val readerScroll = remember(listState, owner) {
        object : androidx.compose.ui.input.nestedscroll.NestedScrollConnection {
            private var towardLatest = false
            override fun onPreScroll(available: androidx.compose.ui.geometry.Offset,
                                     source: androidx.compose.ui.input.nestedscroll.NestedScrollSource): androidx.compose.ui.geometry.Offset {
                if (source == androidx.compose.ui.input.nestedscroll.NestedScrollSource.UserInput && available.y != 0f) {
                    userScrollSession = true
                    reviewingPermission = false
                    holdingReply = false
                    towardLatest = available.y < 0f
                    if (!towardLatest) followsLatest = false
                }
                return androidx.compose.ui.geometry.Offset.Zero
            }
            override fun onPostScroll(consumed: androidx.compose.ui.geometry.Offset,
                                      available: androidx.compose.ui.geometry.Offset,
                                      source: androidx.compose.ui.input.nestedscroll.NestedScrollSource): androidx.compose.ui.geometry.Offset {
                if (userScrollSession && consumed.y != 0f) {
                    followsLatest = followAfterViewportChange(followsLatest, true,
                        consumed.y > 0f, !listState.canScrollForward, reviewingPermission)
                }
                return androidx.compose.ui.geometry.Offset.Zero
            }
            override suspend fun onPostFling(consumed: androidx.compose.ui.unit.Velocity,
                                             available: androidx.compose.ui.unit.Velocity): androidx.compose.ui.unit.Velocity {
                // The final native viewport is authoritative, even when the
                // final pointer delta and stop are coalesced into one frame.
                if (userScrollSession && towardLatest && !listState.canScrollForward && !reviewingPermission) {
                    followsLatest = true
                }
                userScrollSession = false
                return androidx.compose.ui.unit.Velocity.Zero
            }
        }
    }

    LaunchedEffect(
        state.compactionSourceRequest,
        state.compactionSourceTargetId,
        timelineMessages.size,
    ) {
        val target = state.compactionSourceTargetId ?: return@LaunchedEffect
        val index = timelineMessages.indexOfFirst { it.id == target }
        if (index < 0) return@LaunchedEffect
        followsLatest = false
        val targetIndex = rows.headerCount + index
        listState.animateScrollToItem(targetIndex)
        onCompactionSourceConsumed(state.compactionSourceRequest)
    }

    // A card that has been answered folds away where it stood. The page does not jump by its height.
    val waitingCard: Any? = rows.host ?: rows.local ?: rows.question
    val lastCard = remember(owner) { arrayOfNulls<Any>(1) }
    val answered = remember(owner, waitingCard == null) {
        lastCard[0]?.takeIf { waitingCard == null }
            ?.let { it to androidx.compose.animation.core.MutableTransitionState(true).apply { targetState = false } }
    }
    androidx.compose.runtime.SideEffect { lastCard[0] = waitingCard }
    var folded by remember(answered) { mutableStateOf(answered == null) }
    LaunchedEffect(answered) { delay(600); folded = true }

    // A reply that already has text when the chat opens was read before. It does not fade in again.
    val readBefore = remember(owner) {
        state.activeAssistantMessage()?.takeIf { it.text.isNotBlank() }?.id ?: state.revealResponseId
    }

    // The view moves with a reply, and for a moment after it for the sources and actions below.
    val live = state.processingState.isGenerating || state.activeResponseId != null
    var moves by remember(listState) { mutableStateOf(false) }
    LaunchedEffect(listState, live) {
        if (live) moves = true
        else if (moves) {
            delay(500)
            moves = false
        }
    }
    val reply = timelineMessages.lastOrNull()?.takeIf { it.role == ChatRole.assistant }
        ?.let { ChatTimelineMotionPolicy.itemKey(owner, it.presentationId) }
    val currentReply by rememberUpdatedState(reply.takeUnless { rows.endsWithQuestion })
    val currentWritten by rememberUpdatedState(timelineMessages.lastOrNull()?.text?.isNotBlank() == true)
    fun holdReply(layout: androidx.compose.foundation.lazy.LazyListLayoutInfo) {
        if (!moves || !followsLatest || holdingReply) return
        val row = layout.visibleItemsInfo.firstOrNull { it.key == currentReply } ?: return
        // Its rows are measured one after another when the chat opens. That is not a new reply.
        if (readBefore != null && row.key == ChatTimelineMotionPolicy.itemKey(owner, readBefore)) return
        val viewport = layout.viewportEndOffset - layout.viewportStartOffset
        if (!replyHold.holds(row.key, currentWritten, row.size, viewport, android.os.SystemClock.uptimeMillis())) return
        holdingReply = true
        // The beginning moves up to where there is room to read. It never moves back.
        val margin = minOf(with(density) { 140.dp.toPx() }, viewport * (1 - NolaReplyMotion.holdToFraction))
        val distance = row.offset - margin
        if (distance > 1f) permissionScope.launch {
            listState.animateScrollBy(distance, tween(NolaReplyMotion.handoffMs, easing = LinearOutSlowInEasing))
        }
    }
    // The first part of a reply needs no scrolling. Its growth counts all the same.
    LaunchedEffect(listState) { snapshotFlow { listState.layoutInfo }.collect { holdReply(it) } }

    // Follow measured overflow frame by frame.
    val hasPendingPermission by rememberUpdatedState(
        state.hostPermissionQueue.isNotEmpty() || state.agentPermissionAction != null
    )
    LaunchedEffect(listState, state.compactionSourceStatus, live, rows.endsWithQuestion, hasPendingPermission) {
        if (state.compactionSourceStatus == CompactionSourceStatus.Loading) return@LaunchedEffect
        fun shouldFollow() = followsLatest && !holdingReply && !userScrollSession && !reviewingPermission &&
            !listState.isScrollInProgress && listState.canScrollForward &&
            (moves || rows.endsWithQuestion || hasPendingPermission)

        snapshotFlow { if (shouldFollow()) listState.layoutInfo else null }
            .conflate()
            .collect { layout ->
                if (layout == null) return@collect
                try {
                    var previous = System.nanoTime()
                    while (true) {
                        val now = androidx.compose.runtime.withFrameNanos { it }
                        val current = listState.layoutInfo
                        holdReply(current)
                        if (!shouldFollow()) break
                        val last = current.visibleItemsInfo.lastOrNull()
                        // A new line pushes the small rows below the reply out of view, and a new question
                        // stands with its reply below the last row. Their size is not known then.
                        val hidden = rowsBelow(current)
                        if (last == null || hidden > NEW_ROWS) {
                            scrollToLatestContent(animated = false)
                            break
                        }
                        val gap = last.offset + last.size - (current.viewportEndOffset - current.afterContentPadding) +
                            if (hidden > 0) current.mainAxisItemSpacing + 2 else 0
                        if (gap <= 1) break
                        val step = if (gap < current.viewportEndOffset - current.viewportStartOffset) {
                            followGlideStep(gap, (now - previous) / 1_000_000f)
                        } else gap.toFloat()
                        previous = now
                        if (listState.dispatchRawDelta(step) == 0f) break
                    }
                } catch (_: kotlinx.coroutines.CancellationException) {
                    kotlinx.coroutines.currentCoroutineContext().ensureActive()
                }
            }
    }

    Column(modifier = modifier.fillMaxSize()) {
        Box(Modifier.weight(1f).fillMaxWidth()) {
        val canShowLatestShortcut by remember(listState) {
            derivedStateOf {
                if (!listState.canScrollForward) return@derivedStateOf false
                // IME resizing can leave a few scrollable pixels at the end of a
                // question. Keep the floating shortcut off the inline actions.
                when (listState.layoutInfo.visibleItemsInfo.lastOrNull()?.contentType) {
                    "user_question", "host_permission", "local_permission",
                    "unknown_effects", "error", "tail" -> false
                    else -> true
                }
            }
        }
        val showLatest = !openingConversation && (!followsLatest || holdingReply) && canShowLatestShortcut && timelineMessages.isNotEmpty()
        val interfaceUsed = remember(listState) { { if (moves) followsLatest = false } }
        androidx.compose.runtime.CompositionLocalProvider(com.nola.ui.generative.LocalUiSurfaceUsed provides interfaceUsed) { LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .nestedScroll(readerScroll)
                .testTag("chat-transcript-list")
                .semantics {
                    this[ChatTranscriptMessageIds] = currentTimelineIds
                },
            state = listState,
            contentPadding = PaddingValues(top = 10.dp, bottom = if (rows.endsWithQuestion) 0.dp else 20.dp),
            verticalArrangement = Arrangement.spacedBy(
                8.dp,
                if (rows.empty) Alignment.CenterVertically
                else Alignment.Top,
            )
        ) {
            if (rows.empty && !openingConversation) {
                item(key = "empty-chat", contentType = "empty") {
                    ChatEmptyState(
                        hasModels = state.availableModels.isNotEmpty(),
                        currentModel = state.currentModel,
                        hybridEnabled = state.hybridDeviceToolsEnabled && state.hybridDeviceCapabilities.isNotEmpty(),
                        suggestions = listOf(
                            stringResource(R.string.chat_suggestion_brainstorm_title) to stringResource(R.string.chat_suggestion_brainstorm_prompt),
                            stringResource(R.string.chat_suggestion_summarize_title) to stringResource(R.string.chat_suggestion_summarize_prompt),
                            stringResource(R.string.chat_suggestion_schedule_title) to stringResource(R.string.chat_suggestion_schedule_prompt),
                            stringResource(R.string.chat_suggestion_translate_title) to stringResource(R.string.chat_suggestion_translate_prompt)
                        ),
                        onSuggestion = onSuggestion,
                        onPrimaryAction = if (state.availableModels.isEmpty()) onOpenModels else onChooseConfiguredModel,
                        onOpenHost = onOpenHost,
                        loadingModels = !state.modelCatalogLoaded && state.currentModel == null && state.error == null,
                    )
                }
            }

            if (state.compactionSourceStatus != CompactionSourceStatus.Idle) {
                item(key = "compaction-source-status", contentType = "status") {
                    Text(
                        text = stringResource(
                            when (state.compactionSourceStatus) {
                                CompactionSourceStatus.Loading -> R.string.compaction_source_loading
                                CompactionSourceStatus.Unavailable -> R.string.compaction_source_unavailable
                                CompactionSourceStatus.Failed -> R.string.compaction_source_failed
                                CompactionSourceStatus.Idle -> R.string.compaction_source_loading
                            },
                        ),
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 6.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            rows.rejected?.let { receipt ->
                item(key = "rejected-ui-action-${receipt.identity.submissionId}", contentType = "rejected_ui_action") {
                    Column(Modifier.padding(16.dp).testTag("chat.uiAction.rejected")) {
                        Text(stringResource(R.string.chat_ui_action_not_executed))
                        TextButton(onClick = onCancelQueuedUiAction, enabled = !state.cancellingQueuedUiAction,
                            modifier = Modifier.testTag("chat.uiAction.cancel")) {
                            Text(stringResource(R.string.chat_ui_action_remove))
                        }
                    }
                }
            }
            uiSurfaceFailure?.let { message -> item(key = "ui-surface-error", contentType = "surface_error") {
                Text(message, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
            } }
            if (showEarlierHistory) {
                item(key = "chat.history.loadEarlier", contentType = "load_earlier") {
                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                        TextButton(
                            modifier = Modifier.testTag("chat.history.loadEarlier"),
                            enabled = canLoadEarlier && !loadingEarlier,
                            onClick = loadEarlier,
                        ) { Text(stringResource(R.string.chat_task_details_earlier)) }
                    }
                }
            }
            val lastAssistantMessageId = timelineMessages.lastOrNull { it.role == com.nola.domain.model.ChatRole.assistant }?.id
            items(
                timelineMessages,
                key = { ChatTimelineMotionPolicy.itemKey(owner, it.presentationId) },
                // New tools or surfaces do not change the identity of a live reply.
                contentType = { if (it.role == ChatRole.user) "msg_user" else "msg_assistant" },
            ) { message ->
                val isActiveResponse = message.id == state.activeResponseId
                val shouldAnimateEntrance = remember(message.id) {
                    message.role == ChatRole.user && state.processingState.isGenerating && message.id in appendedMessageIds
                }
                val entranceModifier = if (shouldAnimateEntrance) {
                    var entranceFinished by remember(message.id) { mutableStateOf(false) }
                    val entranceAlpha = remember(message.id) { Animatable(0f) }
                    val entranceOffset = remember(message.id) { Animatable(8f) }
                    LaunchedEffect(message.id) {
                        if (!entranceFinished) {
                            try {
                                kotlinx.coroutines.coroutineScope {
                                    launch {
                                        entranceAlpha.animateTo(1f, tween(NolaMotion.messageEntrance, easing = NolaMotion.streamRevealEasing))
                                    }
                                    launch {
                                        entranceOffset.animateTo(0f, tween(NolaMotion.messageEntrance, easing = NolaMotion.streamRevealEasing))
                                    }
                                }
                            } finally {
                                entranceFinished = true
                            }
                        }
                    }
                    if (!entranceFinished) {
                        Modifier.fillMaxWidth().graphicsLayer {
                            alpha = entranceAlpha.value
                            translationY = entranceOffset.value.dp.toPx()
                        }
                    } else {
                        Modifier.fillMaxWidth()
                    }
                } else {
                    Modifier.fillMaxWidth()
                }
                val ownerTurnId = if (isActiveResponse) {
                    state.activeTurnId
                } else {
                    message.meta?.get(AGENT_CORE_TURN_ID_META_KEY)
                }
                Box(
                    modifier = entranceModifier,
                    contentAlignment = Alignment.TopCenter
                ) {
                    Column(Modifier.widthIn(max = ChatColumnMaxWidth)) {
                    val taskHandlesForMessage = remember(state.coreTaskProjection.sessionId, message.canonicalParts, taskHandlesById) {
                        canonicalTaskHandles(state.coreTaskProjection.sessionId, message.canonicalParts, taskHandlesById)
                    }
                    val onRegenerateForMessage: (() -> Unit)? = if (message.role == com.nola.domain.model.ChatRole.assistant &&
                        !isActiveResponse && !state.processingState.blocksInput &&
                        message.id == lastAssistantMessageId &&
                        onRegenerateAssistantMessage != null
                    ) { { onRegenerateAssistantMessage(message) } } else null
                    val uiPartRenderer: @Composable (com.nola.data.local.UiReferencePresentation) -> Unit = { part ->
                        CanonicalUiReference(part, uiSurfaces, onUiReadHistory, effectiveOnUiSubmit, onUiAccepted, onUiRestore, onUiPreview)
                    }
                    // Keep the same disclosure owner when a live row becomes history.
                    val activityChoices = rememberActivityChoices(message.conversationId, message.presentationId)
                    // Collect only inside the active lazy item. Keep MessageBubble at one
                    // call site so a terminal projection does not recreate its TextViews.
                    val live = if (isActiveResponse && streamingState != null) {
                        streamingState.collectAsStateWithLifecycle().value.takeIf {
                            it.isStreaming && state.processingState.isGenerating &&
                                it.conversationId == state.conversationId && it.assistantMessageId == message.id
                        }
                    } else null
                    val renderedMessage = if (live == null || message.canonicalParts.isNotEmpty() ||
                        (live.currentResponse == message.text && live.replyProgress == message.replyProgress)) message
                    else message.copy(text = live.currentResponse, replyProgress = live.replyProgress)
                    val historicalThinking = if (isActiveResponse) "" else remember(message.meta) { decodeAgentThinkingFromMeta(message.meta) }
                    MessageBubble(
                        message = renderedMessage,
                        activityDisclosure = activityChoices,
                        isConversationGenerating = state.processingState.blocksInput || state.executionTeardownPending,
                        modifier = Modifier.widthIn(max = ChatColumnMaxWidth),
                        isActiveResponse = isActiveResponse,
                        revealOnFirstComposition = isActiveResponse || message.id == state.revealResponseId,
                        replyEntrance = Modifier.takeIf { message.id == readBefore },
                        isStreaming = isActiveResponse && state.processingState.isGenerating,
                        modelRetry = state.modelRetry.takeIf { isActiveResponse },
                        isCompactingContext = isActiveResponse && state.traceProjection.phase == "compacting",
                        thinking = if (isActiveResponse) live?.thinking ?: state.thinking else historicalThinking,
                        thinkingFinished = live?.thinkingFinished ?: state.thinkingFinished,
                        thinkingEnabled = state.currentParameters.enableThinking,
                        liveToolEvents = if (isActiveResponse) live?.activeToolEvents ?: state.toolEvents else emptyList(),
                        toolInteraction = if (isActiveResponse) state.toolInteraction else null,
                        liveAnswerSources = if (isActiveResponse) state.answerSources else emptyList(),
                        taskHandles = taskHandlesForMessage,
                        taskGuidance = state.coreTaskProjection.guidance,
                        conversationId = state.conversationId,
                        botName = activeBot?.botName,
                        botAvatarColor = activeBot?.botAvatarColor,
                        botAvatarImage = activeBot?.botAvatarImage,
                        onCancelTask = onCancelTask,
                        loadTaskDetail = loadTaskDetail,
                        onSendTaskGuidance = onSendTaskGuidance,
                        onCompactionSourceRequested = onCompactionSourceRequested,
                        onMessageActions = onMessageActions?.let { show -> { show(message) } },
                        onResendEditedMessage = onResendEditedMessage,
                        onRegenerate = onRegenerateForMessage,
                        onQuote = onQuoteMessage,
                        onExpertMention = onExpertMention,
                        uiPartContent = uiPartRenderer,
                    )
                    if (message.role == com.nola.domain.model.ChatRole.user) {
                        expertReplies[message.id].orEmpty().forEach { reply ->
                            key(reply.submissionId) {
                                ConversationExpertReplyBubble(reply, expertColors[reply.participant.agentId], Modifier.padding(top = 6.dp), onResolveHostPermission,
                                    onAllowAlwaysHostPermission,
                                    onResolveLocalPermission, onHostPermissionInstruction, onLocalPermissionInstruction,
                                    uiPartContent = { part -> CanonicalUiReference(part, uiSurfaces, onUiReadHistory, effectiveOnUiSubmit, onUiAccepted, onUiRestore, onUiPreview) })
                            }
                        }
                    }

                    }
                }
            }

            rows.summary?.let { summary ->
                item(key = "v2_compaction_summary", contentType = "compaction_summary") {
                    V2CompactionSummaryBanner(
                        summary = summary,
                        onDismiss = onDismissV2CompactionSummary,
                    )
                }
            }

            val questionQueue = state.userQuestionQueue
            rows.question?.let { prompt ->
                item(key = "v2_user_question_${prompt.requestId}", contentType = "user_question") {
                    UserQuestionCard(
                        requestId = prompt.requestId,
                        question = prompt.question,
                        options = prompt.options,
                        isSubmitting = state.submittingUserQuestionId == prompt.requestId,
                        pendingCount = questionQueue.size,
                        onRespond = onRespondV2UserQuestion,
                    )
                }
            }

            rows.host?.let { request ->
                val taskAttribution = request.taskId?.let { taskId ->
                    state.coreTaskProjection.tasks[taskId]?.lineage?.title?.takeIf { it.isNotBlank() } ?: taskId
                }
                item(key = "host_permission_${request.id}", contentType = "host_permission") {
                    HostPermissionCard(
                        request = request,
                        onDecision = onResolveHostPermission,
                        onInstruction = onHostPermissionInstruction,
                        onAllowAlways = onAllowAlwaysHostPermission,
                        taskAttribution = taskAttribution,
                        pendingCount = state.hostPermissionQueue.size,
                        hostDisplayName = hostDisplayName,
                    )
                }
            }
            rows.local?.let { request ->
                item(key = "local_agent_permission_${request.requestId}", contentType = "local_permission") {
                    LocalPermissionCard(request, onResolveLocalPermission, onLocalPermissionInstruction)
                }
            }

            if (state.currentModel?.source != ModelInfo.ModelSource.WebHost || state.hostOnline != false) state.error?.let { error ->
                item(key = "error", contentType = "error") {
                    ChatErrorInlineRow(
                        message = error,
                        onRetry = onRefreshHost ?: onEditAndRetry,
                        onDismiss = onDismissError,
                    )
                }
            }

            // Place the bottom tail anchor after all messages, V2 cards, permission cards,
            // and error recovery cards so scrollToLatestContent brings bottom action buttons
            // fully into view without leaving canScrollForward stuck true.
            item(key = "chat-transcript-tail", contentType = "tail") {
                answered?.takeUnless { folded }?.let { (card, leaving) ->
                    androidx.compose.animation.AnimatedVisibility(leaving, exit =
                        androidx.compose.animation.fadeOut(tween(NolaReplyMotion.handoffMs)) +
                            androidx.compose.animation.shrinkVertically(tween(NolaReplyMotion.handoffMs, easing = androidx.compose.animation.core.FastOutSlowInEasing), Alignment.Top),
                        modifier = Modifier.clearAndSetSemantics {}.pointerInput(Unit) {
                            awaitPointerEventScope { while (true) awaitPointerEvent(PointerEventPass.Initial).changes.forEach { it.consume() } }
                        }) {
                        when (card) {
                            is com.nola.domain.model.HostAgentPermissionRequest ->
                                HostPermissionCard(card, { _, _, _ -> }, { _, _ -> }, onAllowAlwaysHostPermission, hostDisplayName = hostDisplayName)
                            is com.nola.core.AndroidAgentPermissionRequest -> LocalPermissionCard(card, { _, _, _ -> }, { _, _ -> })
                            is V2UserQuestionPrompt ->
                                UserQuestionCard(card.requestId, card.question, card.options, isSubmitting = true) { _, _ -> }
                        }
                    }
                }
                Spacer(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(if (rows.endsWithQuestion) NolaSpacing.xs else 12.dp)
                        .testTag(CHAT_TRANSCRIPT_TAIL_TEST_TAG)
                )
            }
        } }
        androidx.compose.animation.AnimatedVisibility(
            visible = showLatest,
            modifier = Modifier.align(Alignment.BottomEnd).padding(end = 14.dp, bottom = 10.dp),
            enter = fadeIn(com.nola.ui.components.nolaTween(NolaMotion.base)) + androidx.compose.animation.slideInVertically(com.nola.ui.components.nolaTween(NolaMotion.base)) { it / 3 },
            exit = fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast)) + androidx.compose.animation.slideOutVertically(com.nola.ui.components.nolaTween(NolaMotion.fast)) { it / 3 },
        ) {
            val fabHaptics = rememberNolaHaptics()
            IconButton(
                onClick = {
                    fabHaptics.selection()
                    reviewingPermission = false
                    holdingReply = false
                    followsLatest = true
                    userScrollSession = false
                    permissionScope.launch { scrollToLatestContent(animated = true) }
                },
                modifier = Modifier.size(48.dp).testTag("chat.transcript.followLatest"),
            ) {
                Surface(Modifier.size(38.dp), shape = CircleShape, color = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f), shadowElevation = 4.dp, border = BorderStroke(0.75.dp, NolaColors.glassBorder)) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(NolaIcons.ArrowDown, stringResource(R.string.room_latest), Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurface)
                    }
                }
            }
        }
        }
        val pendingPermissionVisible by remember(listState, permissionNavigation?.itemKey) {
            derivedStateOf {
                val targetKey = permissionNavigation?.itemKey ?: return@derivedStateOf false
                listState.layoutInfo.visibleItemsInfo.any { it.key == targetKey }
            }
        }
        permissionNavigation?.takeIf { !pendingPermissionVisible }?.let { pending ->
            PendingPermissionNavigation(
                count = pending.count,
                toolName = pending.toolName,
                onReview = {
                    // Navigation only: all decisions still happen on the original
                    // permission card and go through the authoritative runtime.
                    followsLatest = false
                    reviewingPermission = true
                    permissionScope.launch {
                        // A request can resolve while the click is dispatched.
                        // Never navigate using a captured numeric index or target
                        // a replacement request without another explicit click.
                        val target = currentPermissionNavigation
                            ?.takeIf { it.itemKey == pending.itemKey } ?: return@launch
                        if (target.itemIndex < listState.layoutInfo.totalItemsCount) {
                            listState.scrollToItem(target.itemIndex)
                        }
                    }
                }
            )
        }
    }
}

@Composable
internal fun PendingPermissionNavigation(count: Int, toolName: String, onReview: () -> Unit) {
    TextButton(
        onClick = onReview,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .testTag("chat-pending-permission")
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Text(
            pluralStringResource(R.plurals.chat_pending_permission_review, count, count, hostToolDisplayName(toolName)),
            style = MaterialTheme.typography.labelLarge,
        )
    }
}

/** A question, its reply and the small rows at the end. */
private const val NEW_ROWS = 4

@Composable
private fun HostConnectionNotice(
    state: ChatUiState,
    scope: kotlinx.coroutines.CoroutineScope,
    retry: suspend () -> Unit,
    openSettings: () -> Unit,
) {
    // Refreshing the queue outlives this notice, but must stop when its composer goes away.
    val labels = com.nola.ui.components.rememberConnectionStrings("host")
    var checking by remember { mutableStateOf(false) }
    Surface(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)
            .testTag("chat.host.disconnected"),
        shape = RoundedCornerShape(NolaRadius.md), color = NolaColors.warning.copy(alpha = 0.10f),
    ) {
        Row(Modifier.padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(NolaIcons.Error, null, Modifier.size(18.dp), tint = NolaColors.warning)
            Text(state.hostConnectionErrorRes?.let { stringResource(it) } ?: labels("offline"),
                Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurface, style = MaterialTheme.typography.bodyMedium)
            TextButton(enabled = !checking, modifier = Modifier.testTag("chat.host.reconnect"), onClick = {
                if (!checking) {
                    checking = true
                    scope.launch { try { retry() } finally { checking = false } }
                }
            }) {
                if (checking) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                else Text(labels("retry"))
            }
            IconButton(onClick = openSettings) {
                Icon(NolaIcons.Settings, labels("settings"), tint = MaterialTheme.colorScheme.onSurface)
            }
        }
    }
}

@Composable
internal fun ChatErrorInlineRow(
    message: String,
    onRetry: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(NolaIcons.Error, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(16.dp))
        Text(
            text = message, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
            maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        if (onRetry != null) {
            Box(
                modifier = Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(NolaRadius.sm)).clickable(onClick = onRetry).padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.common_retry), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary, maxLines = 1)
            }
        }
        IconButton(onClick = onDismiss, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
            Icon(NolaIcons.Close, contentDescription = stringResource(R.string.chat_error_dismiss), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
        }
    }
}

@Composable
private fun permissionAllowLabel(toolName: String): String = stringResource(
    when (toolName) {
        "device_read_file" -> R.string.permission_action_read_file
        "device_write_file" -> R.string.permission_action_write_file
        "device_clipboard_read" -> R.string.permission_action_read_clipboard
        "device_clipboard_write" -> R.string.permission_action_write_clipboard
        "device_get_location" -> R.string.permission_action_location
        "device_search_calendar_events" -> R.string.permission_action_read_calendar
        "device_create_calendar_event" -> R.string.permission_action_create_calendar
        else -> R.string.permission_action_allow_once
    }
)

private val ChatColumnMaxWidth = 760.dp
private const val MAX_CHAT_ATTACHMENTS = 10

internal fun attachmentUrisFromClip(clip: ClipData?): List<Uri> = buildList {
    if (clip == null) return@buildList
    for (index in 0 until clip.itemCount) {
        clip.getItemAt(index).uri?.let(::add)
    }
}.distinct()

internal fun extractInsertedTextDelta(previousText: String, nextText: String): String? {
    if (nextText.length <= previousText.length) return null
    val minLen = minOf(previousText.length, nextText.length)
    var prefix = 0
    while (prefix < minLen && previousText[prefix] == nextText[prefix]) {
        prefix += 1
    }
    var suffix = 0
    val maxSuffix = minLen - prefix
    while (
        suffix < maxSuffix &&
        previousText[previousText.length - 1 - suffix] == nextText[nextText.length - 1 - suffix]
    ) {
        suffix += 1
    }
    val insertedEnd = nextText.length - suffix
    return if (insertedEnd > prefix) nextText.substring(prefix, insertedEnd) else null
}

private const val MESSAGE_ATTACHMENTS_META_KEY = "nola.attachments"
private const val MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX = "nola-attachments-v1\n"

internal fun attachmentMessageMeta(
    displayText: String,
    attachments: List<AndroidChatAttachment>
): Map<String, String>? {
    if (attachments.isEmpty()) return null
    return mapOf(
        MESSAGE_DISPLAY_TEXT_META_KEY to displayText,
        MESSAGE_ATTACHMENTS_META_KEY to encodeAttachmentPayload(attachments)
    )
}

private fun encodeAttachmentPayload(attachments: List<AndroidChatAttachment>): String = buildString {
    append(MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX)
    attachments.forEach { a ->
        append(escapeAttachmentPayloadField(a.name)).append('\t')
            .append(escapeAttachmentPayloadField(a.typeLabel)).append('\t')
            .append(a.sizeBytes).append('\t')
            .append(escapeAttachmentPayloadField(a.uri)).append('\t')
            .append(escapeAttachmentPayloadField(a.mimeType)).append('\n')
    }
}

private fun escapeAttachmentPayloadField(value: String): String =
    value.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n").replace("\r", "\\r")

private fun unescapeAttachmentPayloadField(value: String): String = buildString(value.length) {
    var i = 0
    while (i < value.length) {
        val c = value[i++]
        if (c != '\\' || i >= value.length) { append(c); continue }
        when (val next = value[i++]) {
            '\\' -> append('\\')
            't' -> append('\t')
            'n' -> append('\n')
            'r' -> append('\r')
            else -> append('\\').append(next)
        }
    }
}

internal data class OriginalRequest(val message: ConversationMessage, val part: ConversationProjectionV1.Part.Attachment)

private val LocalOpeningId = androidx.compose.runtime.compositionLocalOf<String?> { null }
private val LocalOpenOriginal = androidx.compose.runtime.staticCompositionLocalOf<((OriginalRequest) -> Unit)?> { null }

internal data class MessageAttachment(
    val name: String,
    val type: String,
    val sizeBytes: Int,
    val uri: String,
    val mimeType: String,
    val original: ConversationProjectionV1.Part.Attachment? = null,
) {
    val sizeLabel: String get() = attachmentSizeLabel(sizeBytes)
}

internal fun decodeMessageAttachments(meta: Map<String, String>?): List<MessageAttachment> {
    val raw = meta?.get(MESSAGE_ATTACHMENTS_META_KEY).orEmpty()
    if (!raw.startsWith(MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX)) return emptyList()
    return raw.removePrefix(MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX).lineSequence()
        .filter(String::isNotEmpty)
        .mapNotNull { line ->
            val fields = line.split('\t')
            if (fields.size != 5) return@mapNotNull null
            val name = unescapeAttachmentPayloadField(fields[0])
            val size = fields[2].toIntOrNull() ?: return@mapNotNull null
            val uri = unescapeAttachmentPayloadField(fields[3])
            if (name.isBlank() || uri.isBlank()) return@mapNotNull null
            MessageAttachment(name, unescapeAttachmentPayloadField(fields[1]), size, uri, unescapeAttachmentPayloadField(fields[4]).ifBlank { "*/*" })
        }.toList()
}

@Composable
internal fun expertMentionStyle(mentions: List<InlineExpertMention>): VisualTransformation {
    val color = MaterialTheme.colorScheme.primary
    return remember(mentions, color) { VisualTransformation { input ->
        TransformedText(buildAnnotatedString {
            append(input)
            mentions.forEach { ref ->
                if (input.text.startsWith(ref.label, ref.start)) addStyle(SpanStyle(color = color, fontWeight = FontWeight.SemiBold), ref.start, ref.end)
            }
        }, OffsetMapping.Identity)
    } }
}

@Composable
internal fun ChatComposerBar(
    modifier: Modifier = Modifier,
    inputText: String,
    modelControl: @Composable () -> Unit,
    onInputChange: (String) -> Unit,
    attachments: List<AndroidChatAttachment>,
    attachmentMessage: String?,
    isImportingAttachments: Boolean,
    enabled: Boolean,
    isGenerating: Boolean,
    draftWritable: Boolean,
    onAttach: () -> Unit,
    onAttachPhotos: (() -> Unit)? = null,
    onPasteAttachments: (ClipData?) -> Boolean,
    onRemoveAttachment: (String) -> Unit,
    onSendOrStop: () -> Unit,
    awaitingAnswer: Boolean = false,
    onFocusChange: (Boolean) -> Unit = {},
    onMentionKey: (Key) -> Boolean = { false },
    editorFocus: FocusRequester = remember { FocusRequester() },
    controlledEditor: TextFieldValue? = null,
    inlineMentions: List<InlineExpertMention> = emptyList(),
    onEditorChange: ((TextFieldValue) -> Unit)? = null,
    undoMention: () -> Boolean = { false },
    topToolbar: (@Composable () -> Unit)? = null,
    permissionControl: (@Composable () -> Unit)? = null,
    placeholderText: String? = null,
    onToggleSlashCommands: (() -> Unit)? = null,
    isSlashCommandsVisible: Boolean = false,
    queuedMessages: List<QueuedMessageItem> = emptyList(),
    queueInterrupts: Boolean = false,
    queueBusy: Boolean = false,
    queueTextOnlyHint: Boolean = false,
    onSideQuestion: (() -> Unit)? = null,
    onQueueMessage: (() -> Unit)? = null,
    onSteerQueuedNow: ((QueuedMessageItem) -> Unit)? = null,
    onRemoveQueued: ((QueuedMessageItem) -> Unit)? = null,
) {
    val haptics = rememberNolaHaptics()
    var inputFocused by remember { mutableStateOf(false) }
    var editorValue by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(inputText)) }
    // Keep IME composition local; programmatic mention selection updates only the text/caret.
    val currentEditor = controlledEditor ?: if (editorValue.text == inputText) editorValue else
        androidx.compose.ui.text.input.TextFieldValue(inputText, androidx.compose.ui.text.TextRange(inputText.length))
    val attachmentContentReceiver = remember(onPasteAttachments) {
        ReceiveContentListener { transferableContent ->
            if (onPasteAttachments(transferableContent.clipEntry.clipData)) null else transferableContent
        }
    }
    val composerBorder by animateColorAsState(
        targetValue = if (inputFocused) NolaColors.composerBorderFocused else NolaColors.composerBorderUnfocused,
        animationSpec = tween(NolaMotion.controlState, easing = NolaMotion.disclosureEasing), label = "chat-composer-border",
    )
    val canSend = inputText.trim().isNotEmpty() || attachments.isNotEmpty()
    val parsedCommand = ComposerCommand.parse(inputText)
    val hasValidSlashCommand = parsedCommand != null
    val canKeyboardSend = !isGenerating && draftWritable && !queueTextOnlyHint &&
        (parsedCommand?.first != ComposerCommand.btw || onSideQuestion != null) &&
        (hasValidSlashCommand || (enabled && !isImportingAttachments && canSend))
    Column(
        modifier = modifier.testTag("chat.composer").semantics { chatComposerGenerationActive = isGenerating }
            .fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (topToolbar != null) {
            // When the keyboard and queue share the viewport, give the inline
            // question priority over the model and workspace shortcuts.
            val ime = WindowInsets.ime
            val density = LocalDensity.current
            val keyboardVisible by remember(ime, density) {
                derivedStateOf { ime.getBottom(density) > 0 }
            }
            AnimatedVisibility(
                visible = !awaitingAnswer || !keyboardVisible,
                enter = expandVertically(com.nola.ui.components.nolaTween(NolaMotion.controlState)) +
                    fadeIn(com.nola.ui.components.nolaTween(NolaMotion.fast)),
                exit = shrinkVertically(com.nola.ui.components.nolaTween(NolaMotion.controlState)) +
                    fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast)),
            ) { topToolbar() }
        }
        AnimatedVisibility(
            visible = queuedMessages.isNotEmpty(),
            enter = fadeIn(com.nola.ui.components.nolaTween(NolaMotion.fast)) + expandVertically(com.nola.ui.components.nolaTween(NolaMotion.controlState)),
            exit = fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast)) + shrinkVertically(com.nola.ui.components.nolaTween(NolaMotion.controlState)),
        ) {
            // While the tray folds away it still shows what it held.
            val shownQueue = remember { arrayOf(queuedMessages) }
            if (queuedMessages.isNotEmpty()) shownQueue[0] = queuedMessages
            ComposerQueueTray(shownQueue[0], isGenerating, queueInterrupts, queueBusy, onSteerQueuedNow, onRemoveQueued)
        }
        val composerShape = com.nola.ui.theme.NolaContinuousShape(NolaRadius.card)
        Column(
            Modifier.fillMaxWidth().clip(composerShape).background(NolaColors.glassBrush, composerShape)
                .border(0.75.dp, composerBorder, composerShape).padding(horizontal = 8.dp, vertical = 6.dp)
        ) {
            if (attachments.isNotEmpty() || !attachmentMessage.isNullOrBlank() || queueTextOnlyHint) {
                Column(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (attachments.isNotEmpty()) {
                        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            attachments.forEach { AttachmentChip(it, draftWritable) { onRemoveAttachment(it.id) } }
                        }
                    }
                    if (queueTextOnlyHint && attachmentMessage.isNullOrBlank()) {
                        Text(stringResource(R.string.chat_queue_text_only), style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.padding(horizontal = 4.dp).testTag("chat.queue.textOnly"))
                    }
                    if (!attachmentMessage.isNullOrBlank()) {
                        Text(attachmentMessage, style = MaterialTheme.typography.bodySmall,
                            color = if (isImportingAttachments) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                            modifier = Modifier.padding(horizontal = 4.dp))
                    }
                }
                HorizontalDivider(Modifier.padding(horizontal = 4.dp, vertical = 6.dp), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
            }
                val composerFontFamily = com.nola.ui.theme.LocalNolaReadingFont.current.toComposeFontFamily()
                BasicTextField(
                value = currentEditor,
                onValueChange = { value -> if (draftWritable) {
                    if (onEditorChange != null) onEditorChange(value) else { editorValue = value; onInputChange(value.text) }
                } },
                visualTransformation = expertMentionStyle(inlineMentions),
                modifier = Modifier.fillMaxWidth().focusRequester(editorFocus).testTag("chat.composer.input")
                    .onFocusChanged { inputFocused = it.isFocused; onFocusChange(it.isFocused) }
                    .heightIn(min = 44.dp, max = 180.dp).contentReceiver(attachmentContentReceiver)
                    .onPreviewKeyEvent { event ->
                        val noMods = !event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed && !event.isShiftPressed
                        val notComposing = currentEditor.composition == null
                        if (event.type != KeyEventType.KeyDown || !notComposing) false
                        else if (event.key == Key.Z && (event.isCtrlPressed || event.isMetaPressed) && !event.isShiftPressed && undoMention()) true
                        else if (event.key in setOf(Key.DirectionLeft, Key.DirectionRight) && noMods && currentEditor.selection.collapsed && onEditorChange != null &&
                            inlineMentions.any { if (event.key == Key.DirectionLeft) it.end == currentEditor.selection.start else it.start == currentEditor.selection.start }) {
                            val ref = inlineMentions.first { if (event.key == Key.DirectionLeft) it.end == currentEditor.selection.start else it.start == currentEditor.selection.start }
                            onEditorChange(currentEditor.copy(selection = TextRange(if (event.key == Key.DirectionLeft) ref.start else ref.end))); true
                        } else if (noMods && onMentionKey(event.key)) true
                        else if ((event.key == Key.Enter || event.key == Key.NumPadEnter) && !event.isShiftPressed && !event.isAltPressed && event.nativeKeyEvent.repeatCount == 0) {
                            if (isGenerating && onSideQuestion != null) {
                                haptics.send(); onSideQuestion(); true
                            } else if (isGenerating && !hasValidSlashCommand && onQueueMessage != null && inputText.trim().isNotEmpty()) {
                                haptics.send(); onQueueMessage(); true
                            } else if (canKeyboardSend) {
                                haptics.send(); onSendOrStop(); true
                            } else false
                        } else event.key == Key.V && (event.isCtrlPressed || event.isMetaPressed) && !event.isAltPressed && !event.isShiftPressed &&
                            event.nativeKeyEvent.repeatCount == 0 && onPasteAttachments(null)
                    },
                enabled = draftWritable,
                textStyle = MaterialTheme.typography.bodyLarge.copy(
                    color = MaterialTheme.colorScheme.onSurface,
                    fontFamily = composerFontFamily,
                ),
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                maxLines = 6,
                decorationBox = { innerTextField ->
                    Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 10.dp), contentAlignment = Alignment.CenterStart) {
                        if (inputText.isEmpty()) {
                            Text(placeholderText ?: stringResource(R.string.chat_ask_placeholder), style = MaterialTheme.typography.bodyLarge.copy(fontFamily = composerFontFamily),
                                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.85f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        innerTextField()
                    }
                },
            )
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                val attachEnabled = enabled && !isImportingAttachments
                var showAttachMenu by remember { mutableStateOf(false) }
                Box {
                    ComposerCircleButton(
                        enabled = attachEnabled, background = Color.Transparent,
                        contentColor = if (attachEnabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f),
                        onClick = { if (onAttachPhotos != null) showAttachMenu = true else onAttach() },
                    ) {
                        if (isImportingAttachments) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        else Icon(painterResource(R.drawable.nola_plus), stringResource(R.string.chat_attach), Modifier.size(20.dp))
                    }
                    if (onAttachPhotos != null) {
                        NolaMenu(expanded = showAttachMenu, onDismissRequest = { showAttachMenu = false }) {
                            val attachLoc = LocalConfiguration.current.locales[0] ?: java.util.Locale.getDefault()
                            DropdownMenuItem(text = { Text(nolaImageActionLabel("photos", attachLoc)) }, leadingIcon = { Icon(NolaIcons.Image, null, Modifier.size(18.dp)) },
                                onClick = { showAttachMenu = false; onAttachPhotos() })
                            DropdownMenuItem(text = { Text(stringResource(R.string.chat_host_tool_files)) }, leadingIcon = { Icon(NolaIcons.File, null, Modifier.size(18.dp)) },
                                onClick = { showAttachMenu = false; onAttach() })
                        }
                    }
                }
                if (onToggleSlashCommands != null) {
                    ComposerCircleButton(
                        enabled = draftWritable,
                        background = if (isSlashCommandsVisible) MaterialTheme.colorScheme.primary else Color.Transparent,
                        contentColor = if (isSlashCommandsVisible) MaterialTheme.colorScheme.onPrimary
                            else if (draftWritable) MaterialTheme.colorScheme.onSurface
                            else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f),
                        onClick = onToggleSlashCommands,
                    ) {
                        Text(
                            "/",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold,
                            modifier = Modifier.testTag("chat.composer.slash"),
                        )
                    }
                }
                permissionControl?.invoke()
                Spacer(Modifier.weight(1f))
                val hasQueueableDraft = isGenerating && !hasValidSlashCommand && onQueueMessage != null && inputText.trim().isNotEmpty()
                val askSeparately = if (isGenerating) onSideQuestion else null
                AnimatedVisibility(
                    visible = hasQueueableDraft || askSeparately != null,
                    enter = fadeIn(com.nola.ui.components.nolaTween(NolaMotion.fast)) + scaleIn(initialScale = 0.85f),
                    exit = fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast)) + scaleOut(targetScale = 0.85f),
                ) {
                    ComposerCircleButton(
                        enabled = !queueBusy,
                        background = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                        onClick = { haptics.send(); (askSeparately ?: onQueueMessage)?.invoke() },
                    ) {
                        Box(Modifier.testTag(if (askSeparately != null) "chat.composer.btw" else "chat.composer.queue")) {
                            Icon(
                                painterResource(R.drawable.nola_arrow),
                                contentDescription = stringResource(if (askSeparately != null) R.string.chat_btw_ask else R.string.chat_queue_send),
                                modifier = Modifier.size(19.dp),
                            )
                        }
                    }
                }
                val sendEnabled = isGenerating || canKeyboardSend
                val (sendBackground, sendContent) = when {
                    isGenerating -> if (NolaColors.isDark) Color(0xFFD6454A) to Color.White else MaterialTheme.colorScheme.error to MaterialTheme.colorScheme.onError
                    sendEnabled -> MaterialTheme.colorScheme.primary to MaterialTheme.colorScheme.onPrimary
                    else -> NolaColors.composerDisabledFill to MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.82f)
                }
                ComposerCircleButton(sendEnabled, sendBackground, sendContent, { if (isGenerating) haptics.warning() else haptics.send(); onSendOrStop() }) {
                    Box(Modifier.testTag("chat.composer.send")) {
                        AnimatedContent(
                            targetState = if (isGenerating) 1 else 2,
                            transitionSpec = { fadeIn(com.nola.ui.components.nolaTween(NolaMotion.fast)) togetherWith fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast)) },
                            label = "chat-composer-action-icon",
                        ) { target ->
                            Icon(painterResource(if (target == 1) R.drawable.nola_stop else R.drawable.nola_arrow),
                                contentDescription = stringResource(if (target == 1) R.string.chat_stop else R.string.chat_send), modifier = Modifier.size(19.dp))
                        }
                    }
                }
            }
            modelControl()
        }
    }
}

@Composable
private fun ComposerQueueTray(
    queuedMessages: List<QueuedMessageItem>,
    replying: Boolean,
    queueInterrupts: Boolean,
    queueBusy: Boolean,
    onSteerQueuedNow: ((QueuedMessageItem) -> Unit)?,
    onRemoveQueued: ((QueuedMessageItem) -> Unit)?,
) {
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val haptics = rememberNolaHaptics()
    val overflow by remember(list) { derivedStateOf { list.canScrollBackward || list.canScrollForward } }
    val atEnd by remember(list) { derivedStateOf { list.canScrollBackward && !list.canScrollForward } }
    // Nothing goes on by itself after Stop or a failed reply. The moment between two replies is not a pause.
    val rests = !replying && queuedMessages.firstOrNull()?.hostSend == false
    val paused by produceState(false, rests) { if (rests) delay(900); value = rests }
    val reason = queuedMessages.firstOrNull()?.error?.takeIf { paused }
    val trayShape = com.nola.ui.theme.NolaContinuousShape(NolaRadius.card)
    BoxWithConstraints(
        Modifier.fillMaxWidth().testTag("chat.composer.queued-tray").clip(trayShape)
            .background(MaterialTheme.colorScheme.surfaceContainerLow)
            .border(0.75.dp, NolaColors.hairlineBorder, trayShape),
    ) {
        // The dock already consumes IME insets. Budget whole touch targets out of
        // its actual remaining space, including split screen and floating windows.
        val row = 48.dp
        val rows = (maxHeight * 0.20f / row).toInt().coerceIn(1, 3)
        val actionWidth = maxWidth * 0.45f
        Column(Modifier.fillMaxWidth()) {
            Row(
                Modifier.fillMaxWidth().then(
                    if (overflow) Modifier.testTag("chat.queue.jump")
                        .clickable(role = Role.Button) {
                            val target = if (atEnd) 0 else queuedMessages.lastIndex
                            if (target >= 0) scope.launch { list.animateScrollToItem(target) }
                        }.heightIn(min = row)
                    else Modifier.padding(top = 8.dp)
                ).padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(stringResource(if (paused) R.string.chat_queue_paused else R.string.chat_queue_header, queuedMessages.size),
                    style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f))
                if (overflow) {
                    Text(stringResource(if (atEnd) R.string.chat_queue_to_first else R.string.chat_queue_to_last),
                        style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurface)
                    Icon(if (atEnd) NolaIcons.ChevronUp else NolaIcons.ChevronDown,
                        contentDescription = null, tint = MaterialTheme.colorScheme.onSurface, modifier = Modifier.size(18.dp))
                }
            }
            if (reason != null) Text(reason, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite })
            LazyColumn(
                Modifier.fillMaxWidth().padding(start = 12.dp).heightIn(max = row * rows).testTag("chat.queue.list"),
                state = list,
            ) {
                itemsIndexed(queuedMessages, key = { _, item -> item.id }) { index, item ->
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text((index + 1).toString(), style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(item.content, style = MaterialTheme.typography.bodyMedium, maxLines = 1,
                            overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        if (onSteerQueuedNow != null) {
                            TextButton(
                                onClick = { haptics.send(); onSteerQueuedNow(item) },
                                enabled = !queueBusy,
                                modifier = Modifier.widthIn(max = actionWidth).testTag("chat.queue.steer.${item.id}"),
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp),
                            ) {
                                Text(
                                    stringResource(if (queueInterrupts) R.string.chat_queue_interrupt_send else R.string.chat_queue_steer_now),
                                    style = MaterialTheme.typography.labelLarge,
                                )
                            }
                        }
                        IconButton(
                            onClick = { onRemoveQueued?.invoke(item) },
                            enabled = !queueBusy && onRemoveQueued != null,
                            modifier = Modifier.testTag("chat.queue.remove.${item.id}"),
                        ) {
                            Icon(NolaIcons.Close, stringResource(R.string.chat_queue_remove),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AttachmentChip(attachment: AndroidChatAttachment, enabled: Boolean, onRemove: () -> Unit) {
    val shape = RoundedCornerShape(NolaRadius.pill)
    Row(
        modifier = Modifier
            .widthIn(max = 260.dp).clip(shape)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f))
            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f), shape)
            .padding(start = 12.dp, top = 5.dp, end = 4.dp, bottom = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(NolaIcons.File, contentDescription = null, modifier = Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
        Text(
            attachment.name, modifier = Modifier.weight(1f, fill = false),
            style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        Box(
            modifier = Modifier.size(48.dp).clip(CircleShape).clickable(enabled = enabled, role = Role.Button, onClick = onRemove),
            contentAlignment = Alignment.Center,
        ) {
            Icon(NolaIcons.Close, contentDescription = stringResource(R.string.chat_attachment_remove), modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun ComposerCircleButton(
    enabled: Boolean,
    background: Color,
    contentColor: Color,
    onClick: () -> Unit,
    content: @Composable () -> Unit,
) {
    val animSpec = tween<Color>(durationMillis = NolaMotion.controlState, easing = NolaMotion.disclosureEasing)
    val animatedBackground by animateColorAsState(background, animSpec, label = "chat-composer-control-background")
    val animatedContentColor by animateColorAsState(contentColor, animSpec, label = "chat-composer-control-content")
    val interactionSource = remember { MutableInteractionSource() }
    Box(
        modifier = Modifier.size(48.dp).clip(CircleShape)
            .clickable(enabled = enabled, interactionSource = interactionSource, indication = null, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier.size(38.dp).nolaTactilePress(interactionSource = interactionSource).clip(CircleShape).background(animatedBackground),
            contentAlignment = Alignment.Center,
        ) {
            androidx.compose.runtime.CompositionLocalProvider(LocalContentColor provides animatedContentColor) { content() }
        }
    }
}

@Composable
fun ChatEmptyState(
    hasModels: Boolean, currentModel: ModelInfo?, hybridEnabled: Boolean,
    suggestions: List<Pair<String, String>>, onSuggestion: (String) -> Unit, onPrimaryAction: () -> Unit,
    onOpenHost: () -> Unit, loadingModels: Boolean,
) {
    Box(Modifier.fillMaxWidth().padding(vertical = 24.dp), contentAlignment = Alignment.Center) {
        if (loadingModels) {
            CircularProgressIndicator(modifier = Modifier.size(24.dp), strokeWidth = 2.dp)
            return@Box
        }
        if (!hasModels && currentModel == null) {
            Column(
                Modifier.widthIn(max = ChatColumnMaxWidth).fillMaxWidth().padding(horizontal = 18.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = stringResource(R.string.chat_setup_title),
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.padding(bottom = 6.dp),
                )
                Surface(
                    modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(NolaRadius.card),
                    color = MaterialTheme.colorScheme.surface,
                ) {
                    Column {
                        NolaSetupRow(
                            icon = NolaIcons.Plus,
                            title = stringResource(R.string.chat_add_model_cta),
                            detail = stringResource(R.string.chat_empty_no_models),
                            modifier = Modifier.testTag("chat.configureModel").clickable(role = Role.Button, onClick = onPrimaryAction),
                        )
                        HorizontalDivider(Modifier.padding(horizontal = NolaSpacing.lg), color = NolaColors.hairlineBorder)
                        NolaSetupRow(
                            icon = NolaIcons.Host,
                            title = stringResource(R.string.chat_setup_host),
                            detail = stringResource(R.string.chat_setup_host_body),
                            modifier = Modifier.testTag("chat.connectHost").clickable(role = Role.Button, onClick = onOpenHost),
                        )
                    }
                }
            }
            return@Box
        }
        Column(Modifier.widthIn(max = ChatColumnMaxWidth).fillMaxWidth().padding(horizontal = 18.dp), horizontalAlignment = Alignment.Start) {
            Text(stringResource(R.string.chat_empty_title), style = MaterialTheme.typography.headlineSmall.copy(fontSize = 23.sp, lineHeight = 30.sp, letterSpacing = (-0.6).sp),
                fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface, textAlign = TextAlign.Start)
            val guidance = when {
                currentModel == null -> R.string.chat_empty_has_models
                currentModel.source == ModelInfo.ModelSource.WebHost -> if (hybridEnabled) R.string.chat_empty_mode_hybrid else R.string.chat_empty_mode_host
                currentModel.source == ModelInfo.ModelSource.Local -> R.string.chat_empty_mode_device
                else -> R.string.chat_empty_mode_cloud
            }
            Spacer(Modifier.height(10.dp))
            Text(stringResource(guidance), style = MaterialTheme.typography.bodyMedium.copy(fontSize = 15.sp, lineHeight = 22.sp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (currentModel != null) {
                Spacer(Modifier.height(24.dp))
                val icons = listOf(NolaIcons.Activity, NolaIcons.Automation, NolaIcons.Calendar)
                BoxWithConstraints(Modifier.fillMaxWidth()) {
                    val visible = suggestions.take(3)
                    if (maxWidth > 620.dp && LocalDensity.current.fontScale <= 1.15f) {
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            visible.forEachIndexed { idx, (title, prompt) ->
                                Surface(onClick = { onSuggestion(prompt) }, shape = RoundedCornerShape(NolaRadius.panel), color = MaterialTheme.colorScheme.surface,
                                    border = BorderStroke(1.dp, NolaColors.glassBorder), modifier = Modifier.weight(1f).heightIn(min = 112.dp)) {
                                    Column(Modifier.padding(horizontal = 16.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                                            Icon(icons[idx % icons.size], null, Modifier.size(20.dp))
                                            Icon(NolaIcons.External, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.65f))
                                        }
                                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                            Text(title, style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp), fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                                            Text(prompt, style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 17.sp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                                        }
                                    }
                                }
                            }
                        }
                    } else Column(Modifier.fillMaxWidth()) {
                        visible.forEachIndexed { idx, (title, prompt) ->
                            if (idx > 0) HorizontalDivider(Modifier.padding(start = 34.dp), color = MaterialTheme.colorScheme.outlineVariant)
                            Row(Modifier.fillMaxWidth().clickable(role = Role.Button) { onSuggestion(prompt) }.padding(vertical = 8.dp).heightIn(min = 48.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Icon(icons[idx], null, Modifier.size(22.dp))
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                                    Text(prompt, style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                Icon(NolaIcons.External, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            } else {
                Spacer(Modifier.height(20.dp))
                Button(onClick = onPrimaryAction, shape = NolaDialogTokens.buttonShape, colors = nolaPrimaryButtonColors(), border = nolaPrimaryButtonBorder(),
                    elevation = nolaFlatButtonElevation(), contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp), modifier = Modifier.heightIn(min = 44.dp)) {
                    Text(stringResource(R.string.onboarding_choose_model), style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

private fun expertThinkingLength(reply: ChatViewModel.ConversationExpertReply): Int = maxOf(reply.thinking.length,
    reply.message?.canonicalParts?.filterIsInstance<ConversationProjectionV1.Part.Reasoning>()?.sumOf { it.summary?.length ?: 0 } ?: 0)

@Composable
internal fun ConversationExpertReplyBubble(reply: ChatViewModel.ConversationExpertReply, color: String?, modifier: Modifier = Modifier,
    onResolveHostPermission: (String, Boolean, Boolean) -> Unit = { _, _, _ -> },
    onAllowAlwaysHostPermission: ((String) -> Unit)? = null,
    onResolveLocalPermission: (String, Boolean, Boolean) -> Unit = { _, _, _ -> },
    onHostPermissionInstruction: (String, String) -> Unit = { _, _ -> },
    onLocalPermissionInstruction: (String, String) -> Unit = { _, _ -> },
    uiPartContent: (@Composable (com.nola.data.local.UiReferencePresentation) -> Unit)? = null,
) {
    if (reply.message?.conversationId?.let { it != reply.participant.contextConversationId } == true) {
        Text(stringResource(R.string.canonical_message_owner_error), color = MaterialTheme.colorScheme.error,
            modifier = modifier.testTag("expert.reply.owner-error.${reply.submissionId}"))
        return
    }
    val tint = com.nola.ui.components.NolaIdentityColor.fromCore(color).bubble(com.nola.ui.components.NolaColors.isDark)
    val narrow = LocalFoldableWindowState.current.isNarrowCover
    val bubblePadding = if (narrow) 12.dp else 14.dp
    val enteredLive = remember(reply.submissionId) { reply.isStreaming }
    val compactWidth = if (!enteredLive && !reply.isStreaming && reply.message == null)
        expertReplyBubbleWidth(reply.text, bubblePadding) else null
    val interaction = when {
        reply.localPermission?.capability == "user_question" -> ConversationProjectionV1.ActivityState.WaitingForInput
        reply.hostPermission != null || reply.localPermission != null -> ConversationProjectionV1.ActivityState.WaitingForPermission
        else -> null
    }
    val disclosure = rememberActivityChoices(reply.participant.contextConversationId, reply.submissionId)
    val entrance = rememberReplyEntrance(reply.text.isNotBlank(), reply.isStreaming, reply.submissionId)
    Row(modifier.fillMaxWidth().padding(horizontal = nolaPageGutter())
        .testTag("expert.reply.${reply.submissionId}")
        .semantics { expertReplyStreaming = reply.isStreaming; expertReplyThinkingLength = expertThinkingLength(reply) },
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(if (narrow) 8.dp else 10.dp)) {
        ExpertReplyIdentity(reply.participant.displayName, color)
        Column(Modifier.weight(1f), horizontalAlignment = Alignment.Start) {
            val label = stringResource(when (reply.state) {
                "accepted", "queued" -> R.string.room_submission_accepted
                "executing", "running" -> R.string.room_submission_executing
                "completed", "completed_with_warnings" -> R.string.room_submission_completed
                "blocked" -> R.string.room_submission_blocked
                "incomplete" -> R.string.room_submission_incomplete
                "cancelled" -> R.string.room_submission_cancelled
                "failed" -> R.string.chat_response_failed
                else -> R.string.room_submission_unconfirmed
            })
            val bubble = Modifier.widthIn(max = compactWidth?.coerceAtMost(720.dp) ?: 720.dp)
                .clip(RoundedCornerShape(topStart = 5.dp, topEnd = 14.dp, bottomEnd = 14.dp, bottomStart = 14.dp))
                .background(tint).padding(horizontal = bubblePadding, vertical = 10.dp)
            if (reply.message != null) {
                MessageBubble(message = reply.message, conversationId = reply.participant.contextConversationId,
                    contentPadding = PaddingValues(0.dp), assistantContainerColor = tint,
                    isActiveResponse = reply.isStreaming, isStreaming = reply.isStreaming,
                    activityDisclosure = disclosure, toolInteraction = interaction, thinkingFinished = reply.thinkingFinished,
                    replyEntrance = entrance,
                    thinking = reply.thinking, liveToolEvents = reply.toolEvents, uiPartContent = uiPartContent)
                if (!reply.isStreaming && reply.state !in setOf("completed", "completed_with_warnings")) Text(label,
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                Column(bubble) {
                    CanonicalActivityCards(
                        parts = emptyList(), isLive = reply.isStreaming, choices = disclosure.value,
                        onChoicesChanged = { disclosure.value = it }, onReadText = {},
                        hostEvents = reply.toolEvents, fallbackThinking = reply.thinking, thinkingFinished = reply.thinkingFinished,
                        interaction = interaction, hasStreamingText = reply.text.isNotBlank(),
                    )
                    if (reply.text.isNotBlank()) StreamingText(reply.text, reply.isStreaming, modifier = entrance)
                    else if (!reply.isStreaming && interaction == null) Text(label, style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurface)
                }
                if (!reply.isStreaming && reply.text.isNotBlank()) MessageCopyAction(reply.text)
            }
            reply.hostPermission?.let { HostPermissionCard(it, onResolveHostPermission, onHostPermissionInstruction, onAllowAlways = onAllowAlwaysHostPermission) }
            reply.localPermission?.takeIf { reply.permissionAction == null }?.let {
                LocalPermissionCard(it, onResolveLocalPermission, onLocalPermissionInstruction)
            }
        }
    }
}

@Composable
private fun HostPermissionCard(
    request: com.nola.domain.model.HostAgentPermissionRequest,
    onDecision: (String, Boolean, Boolean) -> Unit,
    onInstruction: (String, String) -> Unit,
    onAllowAlways: ((String) -> Unit)? = null,
    taskAttribution: String? = request.taskId,
    pendingCount: Int = 1,
    hostDisplayName: String? = null,
) {
    val canAllowAlways = !request.deviceBridge && request.allowConversation && onAllowAlways != null
    val prefix = request.suggestedPrefix?.trim()?.takeIf { it.isNotEmpty() }
    val alwaysAllowLabel = if (canAllowAlways) {
        if (prefix != null) stringResource(R.string.permission_allow_always_prefix, prefix)
        else stringResource(R.string.permission_allow_always)
    } else null
    PermissionDialog(toolName = request.toolName,
        message = request.message,
        reason = request.message.takeIf { it.isNotBlank() },
        // The preview of a command can end in the middle, so the whole command is shown.
        targetPreview = request.targetPreview.takeUnless { AndroidExecutionStage.isCommand(request.toolName) },
        commandPreview = request.safeReviewText,
        executionLocation = if (request.deviceBridge) stringResource(R.string.permission_location_device)
            else if (!hostDisplayName.isNullOrBlank()) stringResource(R.string.permission_location_host, hostDisplayName)
            else stringResource(R.string.permission_connected_host),
        dataBoundary = stringResource(if (request.deviceBridge) R.string.permission_data_device else R.string.permission_data_host),
        validity = stringResource(if (request.deviceBridge) R.string.permission_valid_once else R.string.permission_valid_choice),
        allowLabel = permissionAllowLabel(request.toolName),
        allowEnabled = request.deviceBridge || !request.safeReviewText.isNullOrBlank(),
        conversationAllowLabel = if (!request.deviceBridge && request.allowConversation) stringResource(R.string.permission_action_allow_conversation) else null,
        onAllowConversation = if (!request.deviceBridge && request.allowConversation) ({ onDecision(request.id, true, true) }) else null,
        alwaysAllowLabel = alwaysAllowLabel,
        onAllowAlways = if (canAllowAlways) ({ onAllowAlways?.invoke(request.id) }) else null,
        onAllow = { onDecision(request.id, true, false) }, onDeny = { onDecision(request.id, false, false) },
        permissionIdentity = request.id, permissionInstructions = request.permissionInstructions,
        taskAttribution = taskAttribution, pendingCount = pendingCount, riskLevel = request.riskLevel,
        onProvideInstruction = if (request.supportsIntervention && !request.deviceBridge && request.nonce != null) ({ instruction -> onInstruction(request.id, instruction) }) else null)
}

@Composable
private fun V2CompactionSummaryBanner(summary: String, onDismiss: () -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.xs).testTag("chat.v2.compactionBanner"),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f)),
        shape = RoundedCornerShape(NolaRadius.md),
    ) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(NolaIcons.Info, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
            Text(summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
            IconButton(onClick = onDismiss, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
                Icon(NolaIcons.Close, contentDescription = stringResource(R.string.common_close), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UserQuestionCard(
    requestId: String,
    question: String,
    options: List<String>,
    isSubmitting: Boolean = false,
    pendingCount: Int = 1,
    onRespond: (String, String?) -> Unit,
) {
    var answerText by com.nola.ui.components.rememberSaveableFor(requestId) { mutableStateOf("") }
    var selectedOption by com.nola.ui.components.rememberSaveableFor(requestId) { mutableStateOf<String?>(null) }
    LaunchedEffect(isSubmitting) { if (!isSubmitting) selectedOption = null }
    // Core puts what the options mean below the question.
    val parts = remember(question) { question.split(Regex("\n{2,}"), limit = 2) }
    Card(
        modifier = Modifier.fillMaxWidth().padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm).testTag("chat.v2.userQuestionCard"),
        colors = CardDefaults.cardColors(containerColor = NolaDialogTokens.containerColor),
        border = BorderStroke(1.dp, NolaDialogTokens.borderColor),
        shape = NolaDialogTokens.shape,
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 12.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(parts.first(), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f).padding(vertical = 10.dp))
                if (pendingCount > 1) {
                    Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primaryContainer, modifier = Modifier.testTag("chat.v2.userQuestionCountBadge")) {
                        Text("1/$pendingCount", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onPrimaryContainer, modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp))
                    }
                }
                TextButton(
                    enabled = !isSubmitting, modifier = Modifier.testTag("chat.v2.question.skip"),
                    onClick = { onRespond(requestId, null) },
                ) { Text(stringResource(R.string.chat_v2_question_skip)) }
            }
            parts.getOrNull(1)?.let { detail ->
                Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.fillMaxWidth().padding(bottom = 10.dp))
            }
            if (options.isNotEmpty()) {
                val shape = NolaDialogTokens.optionShape
                FlowRow(
                    Modifier.fillMaxWidth().padding(bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    options.forEach { option ->
                        val selected = selectedOption == option || answerText == option
                        val interaction = remember { MutableInteractionSource() }
                        Row(
                            Modifier.nolaTactilePress(interaction, pressedScale = NolaMotion.tactileRowScale)
                                .clip(shape)
                                .background(if (selected) NolaDialogTokens.optionSelectedContainerColor else NolaDialogTokens.optionContainerColor)
                                .border(1.dp, if (selected) NolaColors.composerBorderFocused else NolaDialogTokens.optionBorderColor, shape)
                                .clickable(enabled = !isSubmitting, interactionSource = interaction, indication = null, role = Role.Button) {
                                    selectedOption = option
                                    onRespond(requestId, option)
                                }
                                .heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(option, style = MaterialTheme.typography.bodyMedium,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                color = MaterialTheme.colorScheme.onSurface, modifier = Modifier.weight(1f, fill = false))
                            if (isSubmitting && selectedOption == option) {
                                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                            } else {
                                Icon(NolaIcons.Arrow, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            }
            val canSubmit = !isSubmitting && answerText.isNotBlank()
            NolaTextField(
                value = answerText, onValueChange = { answerText = it }, enabled = !isSubmitting,
                modifier = Modifier.fillMaxWidth().testTag("chat.v2.question.input"),
                placeholder = { Text(stringResource(R.string.chat_v2_question_placeholder), style = MaterialTheme.typography.bodyMedium) },
                shape = NolaDialogTokens.optionShape, maxLines = 4,
                trailingIcon = {
                    ComposerCircleButton(
                        enabled = canSubmit,
                        background = if (canSubmit) MaterialTheme.colorScheme.primary else NolaColors.composerDisabledFill,
                        contentColor = if (canSubmit) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant,
                        onClick = { onRespond(requestId, answerText.trim()) },
                    ) {
                        if (isSubmitting && selectedOption == null) {
                            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                        } else {
                            Icon(painterResource(R.drawable.nola_arrow), stringResource(R.string.chat_v2_question_submit), Modifier.size(19.dp))
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun LocalPermissionCard(request: com.nola.core.AndroidAgentPermissionRequest,
    onDecision: (String, Boolean, Boolean) -> Unit, onInstruction: (String, String) -> Unit) {
    if (request.questionOptions != null) {
        UserQuestionCard(request.requestId, request.rationale, request.questionOptions) { id, answer ->
            if (answer == null) onDecision(id, false, false) else onInstruction(id, answer)
        }
        return
    }
    val packageUrl = remember(request.toolName, request.scope) {
        if (request.toolName == "device_github_skill_install") {
            request.scope?.let { scope -> runCatching { JSONObject(scope).optString("url") }.getOrNull() }
                ?.takeIf { it.startsWith("https://github.com/") }
        } else null
    }
    val message = if (packageUrl != null) stringResource(R.string.chat_permission_install_github_skill, packageUrl)
        else request.rationale.ifBlank { request.scope.orEmpty() }
    PermissionDialog(toolName = request.toolName,
        message = message,
        reason = if (packageUrl != null) message else request.rationale.takeIf { it.isNotBlank() },
        targetPreview = request.targetPreview,
        commandPreview = request.scope.takeIf { packageUrl == null },
        executionLocation = stringResource(if(request.originKind=="mcp") R.string.mcp_permission_http_server else R.string.permission_location_device),
        dataBoundary = stringResource(if(request.originKind=="mcp") R.string.mcp_permission_server_and_model else R.string.permission_data_device),
        validity = stringResource(R.string.permission_valid_choice), allowLabel = permissionAllowLabel(request.toolName),
        conversationAllowLabel = if (request.allowConversation) stringResource(R.string.permission_action_allow_conversation) else null,
        onAllowConversation = if (request.allowConversation) ({ onDecision(request.requestId, true, true) }) else null,
        onAllow = { onDecision(request.requestId, true, false) }, onDeny = { onDecision(request.requestId, false, false) },
        permissionIdentity = request.requestId, permissionInstructions = request.permissionInstructions,
        onProvideInstruction = if (request.allowsInstruction) ({ instruction -> onInstruction(request.requestId, instruction) }) else null)
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun MessageBubble(
    message: ConversationMessage,
    modifier: Modifier = Modifier,
    isActiveResponse: Boolean = false,
    revealOnFirstComposition: Boolean = false,
    isStreaming: Boolean = false,
    modelRetry: String? = null,
    isCompactingContext: Boolean = false,
    thinking: String = "",
    thinkingEnabled: Boolean = true,
    liveToolEvents: List<HostAgentToolEvent> = emptyList(),
    liveAnswerSources: List<AnswerSource> = emptyList(),
    taskHandles: List<AgentCoreTaskHandle> = emptyList(),
    taskGuidance: Map<String, AgentCoreTaskGuidanceQueue> = emptyMap(),
    conversationId: String? = null,
    onCancelTask: (String) -> Unit = {},
    loadTaskDetail: (suspend (AgentCoreTaskHandle, String, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)? = null,
    onSendTaskGuidance: suspend (String, String) -> Boolean = { _, _ -> false },
    onCompactionSourceRequested: (CompactionSourceNavigator.Request) -> Unit = {},
    onMessageActions: (() -> Unit)? = null,
    contentPadding: PaddingValues = PaddingValues(horizontal = nolaPageGutter(), vertical = 6.dp),
    isConversationGenerating: Boolean = false,
    assistantContainerColor: Color? = null,
    onResendEditedMessage: ((ConversationMessage) -> Unit)? = null,
    onRegenerate: (() -> Unit)? = null,
    onQuote: ((String) -> Unit)? = null,
    onExpertMention: ((InlineExpertMention) -> Unit)? = null,
    uiPartContent: (@Composable (com.nola.data.local.UiReferencePresentation) -> Unit)? = null,
    readOnlyHistory: Boolean = false,
    historyAuthor: String? = null,
    botName: String? = null,
    botAvatarColor: String? = null,
    botAvatarImage: String? = null,
    activityDisclosure: MutableState<CanonicalActivityDisclosureChoices> = rememberActivityChoices(message.conversationId, message.presentationId),
    toolInteraction: ConversationProjectionV1.ActivityState? = null,
    thinkingFinished: Boolean = false,
    replyEntrance: Modifier? = null,
) {
    var activityChoices by activityDisclosure
    val isUser = message.role == ChatRole.user
    val alignment = if (isUser) Alignment.End else Alignment.Start
    val hasCanonicalTools = message.canonicalParts.any { it is ConversationProjectionV1.Part.Tool }
    val visibleHostToolEvents = when {
        isUser || hasCanonicalTools -> emptyList()
        isActiveResponse && liveToolEvents.isNotEmpty() -> liveToolEvents
        else -> remember(message.meta) { decodeHostToolEventsFromMeta(message.meta) }
    }
    val hasCanonicalSources = message.canonicalParts.any {
        it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation || it is ConversationProjectionV1.Part.Attachment
    }
    val openOriginal = LocalOpenOriginal.current
    val attachments = remember(message.id, message.role, message.meta, message.canonicalParts) {
        message.userAttachments()
    }
    val archivedAnswerSources = remember(message.role, message.meta) {
        if (isUser) emptyList() else decodeAnswerSourcesFromMeta(message.meta)
    }
    val answerSources = when {
        isUser -> emptyList()
        isActiveResponse -> liveAnswerSources
        else -> archivedAnswerSources
    }
    val messageState = message.meta?.get(com.nola.domain.projection.CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY)
    val presentation = remember(message.role, message.canonicalParts, message.historicalParts, message.text,
        message.meta?.get(MESSAGE_DISPLAY_TEXT_META_KEY), messageState, message.replyProgress, isStreaming) {
        messagePresentation(message, isStreaming)
    }
    val visibleText = presentation.answer
    val canonicalBlocks = presentation.blocks
    val filteredHistoricalParts = remember(message.historicalParts) {
        message.historicalParts.filterNot { part ->
            val history = part.projection
            history.canonicalKind == "text" && history.expertMentions != null &&
                history.canonicalText?.let { text -> text.toByteArray(Charsets.UTF_8).size.toLong() == history.canonicalTextUTF8Bytes } == true
        }
    }
    val expertPadding = if (LocalFoldableWindowState.current.isNarrowCover) 12.dp else 14.dp
    val enteredLive = remember(message.presentationId) { isStreaming }
    val compactExpertWidth = if (assistantContainerColor != null && !enteredLive && !isStreaming && thinking.isBlank() &&
        modelRetry == null && !isCompactingContext && visibleHostToolEvents.isEmpty() &&
        taskHandles.isEmpty() && answerSources.isEmpty() &&
        message.canonicalParts.all { it is ConversationProjectionV1.Part.Text }) {
        expertReplyBubbleWidth(visibleText, expertPadding)
    } else null
    val context = LocalContext.current

    CanonicalPartReaderBoundary(message.conversationId, message.id, message.canonicalParts) { onReadText ->
    Row(Modifier.fillMaxWidth().padding(contentPadding), horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.Top) {
    Column(
        modifier = modifier
            .weight(1f)
            .testTag(CHAT_MESSAGE_TEST_TAG_PREFIX + message.id),
        horizontalAlignment = alignment
    ) {
        val replyAttribution = if (!isUser) message.replyAttribution?.takeUnless { it.isNola } else null
        val showsHeaderActivity = !isUser && isStreaming && !readOnlyHistory
        val onlyWords = visibleText.isNotBlank() && thinking.isBlank() && visibleHostToolEvents.isEmpty() &&
            message.canonicalParts.all { it is ConversationProjectionV1.Part.Text }
        if (readOnlyHistory && historyAuthor != null) {
            Text(historyAuthor, Modifier.testTag("chat.history.author.${message.id}").padding(bottom = 4.dp),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        } else if (!isUser && replyAttribution != null) {
            Row(Modifier.padding(bottom = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ReplyAttributionHeader(
                    attribution = replyAttribution,
                    botName = botName,
                    botAvatarColor = botAvatarColor,
                    botAvatarImage = botAvatarImage,
                )
                if (showsHeaderActivity) {
                    ReplyLiveDot(responding = visibleText.isNotBlank(), note = modelRetry.takeIf { onlyWords })
                }
            }
        } else if (!isUser && assistantContainerColor == null) {
            Row(Modifier.padding(bottom = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val markSize = with(LocalDensity.current) { 12.sp.toDp() } + 10.dp
                val resolvedBotName = botName?.trim()?.takeIf { it.isNotEmpty() }
                if (resolvedBotName != null) {
                    com.nola.ui.components.NolaBotAvatarBadge(
                        name = resolvedBotName,
                        avatarColor = botAvatarColor,
                        avatarImage = botAvatarImage,
                        size = markSize,
                    )
                    Text(resolvedBotName, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                } else {
                    Box(
                        Modifier.size(markSize).clip(CircleShape)
                            .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                            .border(0.75.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.45f), CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text("n", fontSize = 12.sp, lineHeight = 14.sp, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onSurface)
                    }
                    Text("Nola", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface)
                }
                if (showsHeaderActivity) {
                    ReplyLiveDot(responding = visibleText.isNotBlank(), note = modelRetry.takeIf { onlyWords })
                }
            }
        }
        if (isUser) {
            HistoricalPartActions(filteredHistoricalParts)
            if (!readOnlyHistory) CompactionSourceActions(conversationId, message.canonicalParts, onCompactionSourceRequested)
            ModelAttemptDisclosures(message.canonicalParts)
        }
        if (isUser) {
            if (visibleText.isNotBlank()) {
                val userBubbleShape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp, bottomEnd = 6.dp, bottomStart = 20.dp)
                val mentionAccent = NolaColors.userBubbleMention
                val userTextColor = NolaColors.userBubbleText
                val styledUserText = remember(visibleText, message.id, message.meta, mentionAccent, onExpertMention) {
                    buildAnnotatedString {
                        append(visibleText)
                        for (ref in runCatching { historyMentions(message.text, message.expertMentionHistory()) }.getOrDefault(emptyList())) {
                            if (!visibleText.startsWith(ref.label, ref.start)) continue
                            addStyle(SpanStyle(color = mentionAccent, fontWeight = FontWeight.SemiBold), ref.start, ref.end)
                            if (onExpertMention != null) addLink(androidx.compose.ui.text.LinkAnnotation.Clickable(ref.agentId) { onExpertMention(ref) }, ref.start, ref.end)
                        }
                    }
                }
                BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
                    val bubbleMaxWidth = (maxWidth * 0.82f).coerceAtMost(520.dp)
                    Surface(Modifier.widthIn(max = bubbleMaxWidth), color = NolaColors.userBubble, contentColor = userTextColor, border = BorderStroke(0.75.dp, NolaColors.userBubbleBorder), shape = userBubbleShape) {
                        SelectionContainer {
                            val userReadingFamily = com.nola.ui.theme.LocalNolaReadingFont.current.toComposeFontFamily()
                            Text(styledUserText, Modifier.padding(horizontal = 16.dp, vertical = 11.dp),
                                style = MaterialTheme.typography.bodyLarge.copy(fontFamily = userReadingFamily, fontSize = 15.5.sp, lineHeight = 23.sp), color = userTextColor)
                        }
                    }
                }
            }
            attachments.forEach { attachment ->
                Row(
                    Modifier.widthIn(max = 420.dp).padding(top = 6.dp).clip(RoundedCornerShape(NolaRadius.md))
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.58f))
                        .clickable(enabled = attachment.original == null || openOriginal != null) {
                            if (attachment.original != null) {
                                openOriginal?.invoke(OriginalRequest(message, attachment.original))
                                return@clickable
                            }
                            runCatching {
                                val intent = Intent(Intent.ACTION_VIEW).apply { setDataAndType(Uri.parse(attachment.uri), attachment.mimeType); addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION) }
                                context.startActivity(Intent.createChooser(intent, attachment.name))
                            }.onFailure { android.widget.Toast.makeText(context, context.getString(R.string.common_open_link_failed), android.widget.Toast.LENGTH_SHORT).show() }
                        }
                        .heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp),
                ) {
                    if (attachment.original != null && LocalOpeningId.current == attachment.original.attachmentId) {
                        CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(if (attachment.mimeType.startsWith("image/")) NolaIcons.Image else NolaIcons.File, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(22.dp))
                    }
                    Column(Modifier.weight(1f)) {
                        Text(attachment.name, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(listOf(attachment.type, attachment.sizeLabel).filter(String::isNotBlank).joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        } else {
            val assistantCardShape = RoundedCornerShape(NolaRadius.message)
            val assistantContainerModifier = if (assistantContainerColor != null) {
                Modifier.widthIn(max = compactExpertWidth?.coerceAtMost(720.dp) ?: 720.dp).clip(assistantCardShape)
                    .background(assistantContainerColor, assistantCardShape).border(0.75.dp, NolaColors.hairlineBorder, assistantCardShape)
                    .padding(horizontal = expertPadding, vertical = 14.dp)
            } else Modifier.fillMaxWidth().widthIn(max = 720.dp).padding(vertical = 2.dp)
            Box(Modifier.replyAttributionAccentBar(replyAttribution)) {
            Column(assistantContainerModifier.closesGently(isStreaming), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                val activity = canonicalBlocks.firstOrNull { it is CanonicalMessageBlock.Activity } as? CanonicalMessageBlock.Activity
                val firstProse = canonicalBlocks.firstOrNull {
                    it is CanonicalMessageBlock.Part && it.part is ConversationProjectionV1.Part.Text
                } as? CanonicalMessageBlock.Part
                // A flat Host payload has no ordered Parts. Only the boundary in
                // this exact receipt may move earlier prose into the disclosure.
                val progress = if (message.canonicalParts.isEmpty()) message.replyProgress else null
                val started = visibleText.isNotBlank()
                val entrance = replyEntrance ?: rememberReplyEntrance(
                    started, isStreaming || revealOnFirstComposition, message.presentationId)
                val activityAtStart = activity == null || canonicalBlocks.firstOrNull() === activity
                val renderActivity: @Composable () -> Unit = {
                    CanonicalActivityCards(
                        parts = activity?.parts.orEmpty(), isLive = isStreaming,
                        choices = activityChoices, onChoicesChanged = { activityChoices = it }, onReadText = onReadText,
                        thinkingEnabled = thinkingEnabled, hasStreamingText = activity?.hasAnswer ?: (started && progress?.betweenSteps(message.text) != true),
                        answered = started, interaction = toolInteraction,
                        hostEvents = visibleHostToolEvents, fallbackThinking = thinking, thinkingFinished = thinkingFinished,
                        replyProgress = progress, hostPreamble = presentation.preamble,
                        modelRetry = modelRetry, compacting = isCompactingContext, allowWaiting = taskHandles.isEmpty(),
                        modifier = if (activity == null || !activityAtStart) Modifier else Modifier.testTag("chat.part.${activity.key}"),
                    )
                }
                if (activityAtStart) renderActivity()
                if (message.canonicalParts.isEmpty()) {
                    if (taskHandles.isNotEmpty()) AgentCoreTaskList(tasks = taskHandles, controls = emptyMap(),
                        loadDetail = loadTaskDetail?.let { loader -> { task, before -> loader(task, message.id, before) } },
                        guidance = taskGuidance, onCancel = onCancelTask, onSendGuidance = onSendTaskGuidance, modifier = Modifier.fillMaxWidth())
                }
                // A plain Host delta and its canonical single-text equivalent share the
                // same renderer, including its parsed blocks and scroll measurements.
                val soleText = firstProse?.takeIf {
                    activityAtStart && canonicalBlocks.size == (if (activity == null) 1 else 2)
                }
                if (message.canonicalParts.isEmpty() || soleText != null) {
                    val body = (soleText?.part as? ConversationProjectionV1.Part.Text)?.disclosedMarkdown
                        ?: visibleText
                    if (body.isNotEmpty()) {
                        val slot = if (soleText == null) Modifier else Modifier.testTag("chat.part.${soleText.key}")
                        Column(slot) {
                            StreamingText(body, isStreaming, revealOnFirstComposition, entrance)
                        }
                    }
                } else {
                    canonicalBlocks.forEach { block ->
                        if (block is CanonicalMessageBlock.Activity && activityAtStart) return@forEach
                        key(block.key) {
                        Column(Modifier.testTag("chat.part.${block.key}")) { when (block) {
                            is CanonicalMessageBlock.Activity -> renderActivity()
                            is CanonicalMessageBlock.Part -> when (val part = block.part) {
                                is ConversationProjectionV1.Part.Text -> if (part.disclosedMarkdown.isNotEmpty()) StreamingText(
                                    text = part.disclosedMarkdown, isStreaming = isStreaming, revealOnFirstComposition = revealOnFirstComposition,
                                    modifier = if (block == firstProse) entrance else Modifier)
                                is ConversationProjectionV1.Part.UiSurface, is ConversationProjectionV1.Part.Historical -> {
                                    if (part is ConversationProjectionV1.Part.Historical) {
                                        HistoricalPartActions(listOf(part))
                                        if (part.projection.canonicalKind == "reasoning" && part.projection.decodedText != null) {
                                            if (thinkingEnabled) ThinkingBlock(part.projection.decodedText.orEmpty(), finished = true)
                                        } else part.projection.timelineText?.takeIf { it.isNotBlank() }?.let { text -> StreamingText(text,
                                            isStreaming = false, modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp)) }
                                    }
                                    com.nola.data.local.uiReferencePresentation(part, conversationId, message.id)?.let { reference ->
                                        if (uiPartContent != null) uiPartContent(reference) else CanonicalUiReferenceUnavailable(reference)
                                    }
                                }
                                is ConversationProjectionV1.Part.Error -> CanonicalErrorPart(part, onReadText, failedMessageHasVisibleText(message))
                                is ConversationProjectionV1.Part.UiAction -> if (part.summary.isNotBlank()) Text(part.summary)
                                is ConversationProjectionV1.Part.Compaction -> if (!readOnlyHistory) CompactionSourceActions(conversationId, listOf(part), onCompactionSourceRequested)
                                is ConversationProjectionV1.Part.ModelAttempt -> ModelAttemptDisclosures(listOf(part))
                                is ConversationProjectionV1.Part.Source, is ConversationProjectionV1.Part.Citation -> Unit
                                is ConversationProjectionV1.Part.Attachment -> CanonicalSourceCards(listOf(part), onReadText)
                                is ConversationProjectionV1.Part.Task -> AgentCoreTaskList(
                                    tasks = taskHandles.filter { it.id == part.taskId },
                                    loadDetail = loadTaskDetail?.let { loader -> { task, before -> loader(task, message.meta?.get("nola.canonicalMessageID") ?: message.id, before) } },
                                    controls = mapOf(part.taskId to part), guidance = taskGuidance, onCancel = onCancelTask,
                                    onSendGuidance = onSendTaskGuidance, modifier = Modifier.fillMaxWidth())
                                else -> Unit
                            }
                        } }
                    } }
                }
                if (messageState == "failed" &&
                    message.canonicalParts.none { it is ConversationProjectionV1.Part.Error && it.code == "run_failed" }
                ) {
                    Text(
                        text = stringResource(
                            if (failedMessageHasVisibleText(message)) R.string.chat_response_failed
                            else R.string.chat_response_failed_empty
                        ),
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
                    )
                }
                if (hasCanonicalSources) CanonicalSourceCards(message.canonicalParts.filter { it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation }, onReadText)
                if (!hasCanonicalSources && answerSources.isNotEmpty()) AnswerSourcesList(answerSources)
            }
            }
        }
        if (!isUser && !isActiveResponse) {
            AnswerContextFooter(message = message)
        }
    val copyText = visibleText
    val canRegenerate = !isUser && !readOnlyHistory && onRegenerate != null && !isStreaming
    val canEditResend = isUser && !readOnlyHistory && onResendEditedMessage != null
    val moreActions = onMessageActions?.takeUnless { readOnlyHistory || isStreaming || copyText.isBlank() }
    val showActionBar = (isUser || !isStreaming) && (copyText.isNotBlank() || canRegenerate || canEditResend || moreActions != null)
    val actionBarContent: @Composable () -> Unit = {
        FlowRow(Modifier.padding(top = if (isUser) 2.dp else 4.dp), horizontalArrangement = Arrangement.spacedBy(2.dp), verticalArrangement = Arrangement.spacedBy(0.dp)) {
            if (copyText.isNotBlank()) {
                MessageCopyAction(copyText, compact = true)
                // Quoting and the selectable source live in the "more" sheet.
                if (moreActions == null && !isUser && !isStreaming) MessageRawOutputAction(copyText, messageId = message.id)
            }
            if (canRegenerate) MessageActionIconButton(NolaIcons.Refresh, stringResource(R.string.chat_regenerate), "chat.message.regenerate.${message.id}", enabled = !isConversationGenerating, tint = LocalContentColor.current, onClick = onRegenerate)
            if (canEditResend) MessageEditAction(message, generating = isConversationGenerating, onResend = onResendEditedMessage)
            if (moreActions != null) MessageActionIconButton(NolaIcons.More, stringResource(R.string.common_more), "chat.message.more.${message.id}", onClick = moreActions)
        }
    }
    if (isActiveResponse) {
        AnimatedVisibility(visible = showActionBar, enter = fadeIn(tween(220)) + expandVertically(tween(220)), exit = fadeOut(tween(120))) { actionBarContent() }
    } else if (showActionBar) actionBarContent()
    }
    }
    }
}

@Composable
private fun CompactionSourceActions(conversationId: String?, parts: List<ConversationProjectionV1.Part>, onRequested: (CompactionSourceNavigator.Request) -> Unit) {
    parts.filterIsInstance<ConversationProjectionV1.Part.Compaction>().forEach { c ->
        if (conversationId == null || c.sourceItemIds.isEmpty()) return@forEach
        Card(
            onClick = { onRequested(CompactionSourceNavigator.Request(conversationId, c.partId, c.sourceItemIds, c.sourceFingerprint)) },
            modifier = Modifier.fillMaxWidth().padding(bottom = 6.dp),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.32f)),
        ) {
            Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                Text(stringResource(R.string.compaction_source_action, c.sourceItemIds.size), style = MaterialTheme.typography.labelLarge)
                if (c.summary.isNotBlank()) Text(c.summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun ModelAttemptDisclosures(parts: List<ConversationProjectionV1.Part>) {
    parts.filterIsInstance<ConversationProjectionV1.Part.ModelAttempt>().forEach { attempt ->
        val presentation = modelAttemptPresentation(attempt)
        var details by remember(attempt.partId) { mutableStateOf(false) }
        val title = when (presentation.kind) {
            ModelAttemptPresentation.Kind.Pending -> R.string.model_attempt_pending
            ModelAttemptPresentation.Kind.Running -> R.string.model_attempt_running
            ModelAttemptPresentation.Kind.Waiting -> R.string.model_attempt_waiting
            ModelAttemptPresentation.Kind.Completed -> R.string.model_attempt_completed
            ModelAttemptPresentation.Kind.Cancelled -> R.string.model_attempt_cancelled
            ModelAttemptPresentation.Kind.Failed -> R.string.model_attempt_failed
            ModelAttemptPresentation.Kind.Restarted -> R.string.model_attempt_restarted
            ModelAttemptPresentation.Kind.RouteChanged -> R.string.model_attempt_route_changed
        }
        val foreground = if (presentation.isFailure) MaterialTheme.colorScheme.onErrorContainer else MaterialTheme.colorScheme.onSurfaceVariant
        Card(modifier = Modifier.fillMaxWidth().padding(bottom = 6.dp),
            colors = CardDefaults.cardColors(containerColor = if (presentation.isFailure)
                MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.38f) else MaterialTheme.colorScheme.surfaceContainerLow)) {
            Row(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                Icon(if (presentation.isFailure) NolaIcons.Error else if (presentation.kind == ModelAttemptPresentation.Kind.Cancelled)
                    NolaIcons.Stop else NolaIcons.Automation, contentDescription = null,
                    tint = if (presentation.isFailure) MaterialTheme.colorScheme.error else foreground)
                Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(stringResource(title), style = MaterialTheme.typography.labelLarge)
                    Text(presentation.modelName, style = MaterialTheme.typography.bodySmall, color = foreground)
                    presentation.successorModelName?.let {
                        Text(stringResource(R.string.model_attempt_next_model, it), style = MaterialTheme.typography.labelSmall, color = foreground)
                    }
                    TextButton(onClick = { details = !details }, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(stringResource(R.string.model_attempt_details))
                    }
                    if (details) {
                        attempt.provider?.takeIf(String::isNotBlank)?.let { Text(stringResource(R.string.model_attempt_provider_field, it), style = MaterialTheme.typography.bodySmall, color = foreground) }
                        attempt.fallbackProvider?.takeIf { attempt.fallbackAttemptId?.isNotBlank() == true && it.isNotBlank() && it != attempt.provider }?.let { Text(stringResource(R.string.model_attempt_next_provider_field, it), style = MaterialTheme.typography.bodySmall, color = foreground) }
                        if (attempt.failure.message.isNotBlank()) Text(attempt.failure.message, style = MaterialTheme.typography.bodySmall, color = foreground)
                    }
                }
            }
        }
    }
}

@Composable
private fun AgentCoreTaskList(
    tasks: List<AgentCoreTaskHandle>,
    controls: Map<String, com.nola.domain.projection.ConversationProjectionV1.Part.Task>,
    loadDetail: (suspend (AgentCoreTaskHandle, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)?,
    guidance: Map<String, AgentCoreTaskGuidanceQueue>,
    onCancel: (String) -> Unit,
    onSendGuidance: suspend (String, String) -> Boolean,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(7.dp)) {
        tasks.forEach { task ->
            key(task.ownerSessionId, task.ownerTurnId, task.id) {
                AgentCoreTaskCard(
                    task = task,
                    control = controls[task.id],
                    loadDetail = loadDetail?.let { loader -> { before -> loader(task, before) } },
                    guidance = guidance[task.id],
                    onCancel = { onCancel(task.id) },
                    onSendGuidance = { onSendGuidance(task.id, it) },
                )
            }
        }
    }
}

internal fun failedMessageHasVisibleText(message: ConversationMessage): Boolean =
    if (message.canonicalParts.isNotEmpty()) {
        message.canonicalParts.any { part ->
            (part is ConversationProjectionV1.Part.Text && part.disclosedMarkdown.isNotBlank()) ||
                (part is ConversationProjectionV1.Part.Historical && !part.projection.timelineText.isNullOrBlank())
        }
    } else {
        message.text.isNotBlank()
    }

@Composable
internal fun AgentCoreTaskCard(
    task: AgentCoreTaskHandle,
    control: ConversationProjectionV1.Part.Task?,
    loadDetail: (suspend (Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)?,
    guidance: AgentCoreTaskGuidanceQueue?,
    onCancel: () -> Unit,
    onSendGuidance: suspend (String) -> Boolean,
) {
    var showDetail by remember(task.id) { mutableStateOf(false) }
    if (showDetail && loadDetail != null) key(task.ownerSessionId, task.ownerTurnId, task.id) {
        TaskChildDetailSheet(loadDetail) { showDetail = false }
    }
    var expanded by remember(task.id) { mutableStateOf(false) }
    var draft by com.nola.ui.components.rememberSaveableFor(listOf(task.ownerSessionId, task.ownerTurnId, task.id)) { mutableStateOf("") }
    var sendingGuidance by remember(task.ownerSessionId, task.ownerTurnId, task.id) { mutableStateOf(false) }
    val guidanceScope = rememberCoroutineScope()
    val active = task.state.isActive
    val waitingForInput = control?.state == ConversationProjectionV1.ActivityState.WaitingForInput
    val stallTimeout = task.isStallTimeout
    val stallWarning = task.isStallWarning
    val terminalIcon = when (task.state) {
        AgentCoreTaskState.Sealed -> NolaIcons.Info
        AgentCoreTaskState.Completed -> NolaIcons.Check
        AgentCoreTaskState.Failed -> NolaIcons.Error
        AgentCoreTaskState.Cancelled -> NolaIcons.Close
        else -> null
    }
    val statusBadgeText = when {
        stallTimeout -> stringResource(R.string.chat_task_stall_timeout)
        stallWarning -> stringResource(R.string.chat_task_stall_warning)
        task.cancelRequested && active -> stringResource(R.string.chat_task_status_cancelling)
        task.state == AgentCoreTaskState.Queued -> stringResource(R.string.chat_task_status_queued)
        task.state == AgentCoreTaskState.Running -> stringResource(R.string.chat_task_status_running)
        task.state == AgentCoreTaskState.Waiting -> stringResource(R.string.chat_task_status_waiting)
        task.state == AgentCoreTaskState.Suspended -> stringResource(R.string.chat_task_status_suspended)
        task.state == AgentCoreTaskState.RetryWaiting -> stringResource(R.string.chat_task_status_retrying)
        else -> null
    }
    val statusBadgeTint = when {
        stallTimeout || (task.cancelRequested && active) -> MaterialTheme.colorScheme.error
        stallWarning -> NolaColors.warning
        else -> MaterialTheme.colorScheme.primary
    }
    val readableDetailText = if (task.hasStallAlert) task.statusMessage?.takeIf { it.isNotBlank() }
        else task.statusMessage?.takeIf { it.isNotBlank() } ?: task.currentStep?.takeIf { it.isNotBlank() }
    Column(
        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.md)).background(when {
            stallTimeout -> MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.28f)
            stallWarning -> NolaColors.warning.copy(alpha = 0.10f)
            else -> MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f)
        }),
    ) {
        val toggleLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand)
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("chat.task.card.${task.id}")
                .clickable(role = Role.Button, onClickLabel = toggleLabel) { expanded = !expanded }.padding(horizontal = 11.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            when {
                stallTimeout || stallWarning -> Icon(NolaIcons.Warning, statusBadgeText, Modifier.size(18.dp), tint = if (stallTimeout) MaterialTheme.colorScheme.error else NolaColors.warning)
                waitingForInput -> Icon(NolaIcons.Info, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.tertiary)
                active -> CircularProgressIndicator(Modifier.size(18.dp).testTag("chat.task.running.${task.id}"), strokeWidth = 2.dp)
                terminalIcon != null -> Icon(terminalIcon, null, Modifier.size(18.dp), tint = when (task.state) {
                    AgentCoreTaskState.Sealed -> MaterialTheme.colorScheme.onSurfaceVariant
                    AgentCoreTaskState.Completed -> MaterialTheme.colorScheme.primary
                    else -> MaterialTheme.colorScheme.error
                })
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                val fallbackTaskTitle = stringResource(when (task.kind) {
                    AgentCoreTaskKind.Agent -> R.string.chat_task_agent
                    AgentCoreTaskKind.Tool -> R.string.chat_task_tool
                    AgentCoreTaskKind.Skill -> R.string.chat_task_skill
                    AgentCoreTaskKind.DataRefresh -> R.string.chat_task_data_refresh
                })
                val heading = if (task.isDeviceTask) task.taskHeading() ?: stringResource(R.string.verify_title)
                    else task.lineage.title?.takeIf(String::isNotBlank) ?: fallbackTaskTitle
                Text(
                    heading,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                )
                TaskAssignmentInfo(task)
                val routingTarget = formatTaskExecutionTarget(task.executionBackend, task.resolvedModel)
                if (statusBadgeText != null || routingTarget != null) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        statusBadgeText?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = statusBadgeTint, fontWeight = FontWeight.SemiBold) }
                        routingTarget?.let {
                            TaskExecutionTargetPill(
                                text = it,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                    }
                }
                if (task.awaitingCoordinatorReply && !waitingForInput) {
                    WorkerCoordinatorNotice()
                } else {
                    readableDetailText?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                }
                if (waitingForInput) ActivityStateBadge(ConversationProjectionV1.ActivityState.WaitingForInput)
                if (task.state == AgentCoreTaskState.Sealed) Text(stringResource(R.string.chat_task_sealed), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            task.progress?.takeIf { active }?.let { Text("${(it * 100).toInt()}%", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            com.nola.ui.components.NolaDisclosureChevron(expanded = expanded, modifier = Modifier.size(18.dp), contentDescription = toggleLabel)
        }
        AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            Column(Modifier.padding(start = 11.dp, end = 11.dp, bottom = 11.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (task.lineage.childSessionId != null && loadDetail != null) TextButton(
                    onClick = { showDetail = true }, modifier = Modifier.testTag("chat.task.detail.open.${task.id}")) { Text(stringResource(R.string.chat_task_details_open)) }
                guidance?.pending?.lastOrNull()?.let { pending ->
                    Text(stringResource(R.string.chat_task_guidance_pending), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
                    Text(pending.content, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                if (active && control?.supportsGuidance == true && !control.parentRunId.isNullOrBlank() && !task.cancelRequested) {
                    NolaTextField(
                        value = draft, onValueChange = { draft = it }, modifier = Modifier.fillMaxWidth(), singleLine = true,
                        textStyle = MaterialTheme.typography.bodySmall, placeholder = { Text(stringResource(R.string.chat_task_guidance_placeholder)) },
                        trailingIcon = {
                            IconButton(enabled = draft.isNotBlank() && !sendingGuidance, onClick = {
                                val submitted = draft; sendingGuidance = true
                                guidanceScope.launch {
                                    try { if (onSendGuidance(submitted.trim()) && draft == submitted) draft = "" }
                                    finally { sendingGuidance = false }
                                }
                            }) { Icon(NolaIcons.Arrow, contentDescription = stringResource(R.string.chat_task_guidance_send)) }
                        },
                    )
                }
                if (active && control?.supportsCancellation == true && !control.parentRunId.isNullOrBlank() && !task.cancelRequested) {
                    TextButton(onClick = onCancel) { Text(stringResource(R.string.chat_task_cancel)) }
                }
            }
        }
    }
}

internal fun formatTaskExecutionTarget(
    executionBackend: String?,
    resolvedModel: String?,
): String? {
    val backend = executionBackend?.trim()?.takeIf { it.isNotEmpty() }?.let { com.nola.domain.model.ExternalAgents.find(it)?.name ?: it }
    val model = resolvedModel?.trim()?.takeIf { it.isNotEmpty() }
    val parts = buildList {
        if (backend != null) add(backend)
        if (model != null && !model.equals(backend, ignoreCase = true)) {
            add(model)
        }
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

@Composable
internal fun TaskExecutionTargetPill(
    text: String,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(NolaRadius.pill)
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f), shape)
            .border(0.75.dp, MaterialTheme.colorScheme.outlineVariant, shape)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    )
}

@Composable
internal fun AnswerSourceRowCard(index: Int, title: String, uri: String, onClick: () -> Unit, trailing: (@Composable () -> Unit)? = null) {
    val rowShape = RoundedCornerShape(NolaRadius.md)
    val rowFill = if (NolaColors.isDark) Color.White.copy(alpha = 0.06f) else MaterialTheme.colorScheme.surface
    val hostLabel = remember(uri) { runCatching { Uri.parse(uri).host }.getOrNull()?.takeIf { it.isNotBlank() } }
    Row(
        Modifier.fillMaxWidth().clip(rowShape).background(rowFill, rowShape).border(0.75.dp, NolaColors.hairlineBorder, rowShape)
            .padding(start = 10.dp, end = if (trailing != null) 4.dp else 10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            Modifier.weight(1f).then(if (trailing != null) Modifier.heightIn(min = 42.dp) else Modifier)
                .clickable(enabled = isExternalAnswerSource(uri), role = Role.Button, onClick = onClick).padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("[${index + 1}]", style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold), color = MaterialTheme.colorScheme.onSurfaceVariant)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text(title, style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium), color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (hostLabel != null) Text(hostLabel, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        trailing?.invoke()
    }
}

@Composable
internal fun AnswerSourcesList(sources: List<AnswerSource>) {
    val context = LocalContext.current
    val references = sources.distinctBy { listOf(it.uri, it.section, it.page, it.lineStart, it.lineEnd) }
    var expanded by remember(sources.firstOrNull()?.id) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("${stringResource(R.string.chat_sources_title)} ${references.size}", style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium), color = MaterialTheme.colorScheme.onSurfaceVariant)
        references.take(if (expanded) references.size else 3).forEachIndexed { idx, src ->
            AnswerSourceRowCard(idx, src.title, src.uri, onClick = { openAnswerSource(context, src) })
        }
        if (references.size > 3) TextButton(onClick = { expanded = !expanded }) {
            Text(stringResource(if (expanded) R.string.chat_sources_fewer else R.string.chat_sources_all), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

internal fun openAnswerSource(context: android.content.Context, source: AnswerSource) {
    if (!isExternalAnswerSource(source.uri)) return
    runCatching {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(source.uri))
        context.startActivity(Intent.createChooser(intent, source.title))
    }.onFailure {
        android.widget.Toast.makeText(context, R.string.common_open_link_failed, android.widget.Toast.LENGTH_SHORT).show()
    }
}

private enum class MessageActionSheetStep { Actions, TeachFeedback }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatMessageActionSheet(
    message: ConversationMessage,
    displayText: String = visibleMessageDisplayText(message),
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onQuote: (() -> Unit)?,
    onSaveLearning: ((String, Boolean) -> Unit)?,
) {
    var step by rememberSaveable(message.id) { mutableStateOf(MessageActionSheetStep.Actions) }
    var focus by rememberSaveable(message.id) { mutableStateOf(ChatLearningFocus.Concise) }
    var note by rememberSaveable(message.id) { mutableStateOf("") }
    var appliesToFuture by rememberSaveable(message.id) { mutableStateOf(true) }
    var discard by remember { mutableStateOf(false) }
    var discardToActions by remember { mutableStateOf(false) }
    val dirty = step == MessageActionSheetStep.TeachFeedback &&
        (note.isNotEmpty() || !appliesToFuture || focus != ChatLearningFocus.Concise)
    val requestDismiss = { if (dirty) { discardToActions = false; discard = true } else onDismiss() }
    val requestBackToActions = { if (dirty) { discardToActions = true; discard = true } else step = MessageActionSheetStep.Actions }
    BackHandler(enabled = step == MessageActionSheetStep.TeachFeedback) { requestBackToActions() }
    if (discard) {
        com.nola.ui.components.DiscardChangesDialog(
            onDiscard = {
                discard = false
                if (discardToActions) {
                    note = ""; appliesToFuture = true; focus = ChatLearningFocus.Concise; step = MessageActionSheetStep.Actions
                } else onDismiss()
            },
            onKeepEditing = { discard = false },
        )
    }
    val defaultStatement = stringResource(focus.statementRes)
    com.nola.ui.components.NolaModalBottomSheet(
        onDismissRequest = requestDismiss,
        sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(false, dirty) { discardToActions = false; discard = true },
    ) {
        AnimatedContent(
            targetState = step,
            transitionSpec = { fadeIn(tween(NolaMotion.controlState)) togetherWith fadeOut(tween(NolaMotion.fast)) },
            label = "chat-message-action-sheet-step",
        ) { currentStep ->
            when (currentStep) {
                MessageActionSheetStep.Actions -> Column(
                    modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(horizontal = 18.dp).padding(bottom = 24.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(stringResource(R.string.chat_message_actions_title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 4.dp))
                    Text(stringResource(R.string.canonical_reader_snapshot), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    SelectionContainer {
                        Text(
                            displayText,
                            modifier = Modifier.fillMaxWidth().heightIn(max = 260.dp).verticalScroll(rememberScrollState())
                                .clip(RoundedCornerShape(NolaRadius.md)).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.46f))
                                .padding(horizontal = 13.dp, vertical = 11.dp),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    ChatMessageActionRow(NolaIcons.Copy, stringResource(R.string.chat_message_action_copy), onClick = onCopy)
                    if (onQuote != null) ChatMessageActionRow(NolaIcons.Quote, stringResource(R.string.chat_quote), onClick = onQuote)
                    if (onSaveLearning != null) {
                        ChatMessageActionRow(NolaIcons.Sparkle, stringResource(R.string.chat_message_action_teach), tint = MaterialTheme.colorScheme.primary) {
                            step = MessageActionSheetStep.TeachFeedback
                        }
                    }
                }
                MessageActionSheetStep.TeachFeedback -> Column(
                    modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().navigationBarsPadding().padding(horizontal = 20.dp).padding(bottom = 28.dp),
                    verticalArrangement = Arrangement.spacedBy(18.dp),
                ) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        NolaIconButton(label = stringResource(R.string.common_back), onClick = requestBackToActions) {
                            Icon(painterResource(R.drawable.nola_back), contentDescription = stringResource(R.string.common_back))
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(stringResource(R.string.chat_learning_title), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.chat_learning_subtitle), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
                        Text(stringResource(R.string.chat_learning_preview), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(
                            displayText,
                            modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.md)).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.52f)).padding(12.dp),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        ChatLearningFocus.entries.forEach { item ->
                            com.nola.ui.components.NolaChoiceFilterChip(selected = focus == item, onClick = { focus = item }, label = { Text(stringResource(item.titleRes)) })
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
                        Text(stringResource(R.string.chat_learning_note), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                        Box(Modifier.fillMaxWidth().heightIn(min = 92.dp).clip(RoundedCornerShape(NolaRadius.md)).background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.48f)).padding(12.dp)) {
                            val composerFontFamily = com.nola.ui.theme.LocalNolaReadingFont.current.toComposeFontFamily()
                            BasicTextField(
                                value = note, onValueChange = { note = it }, modifier = Modifier.fillMaxWidth(),
                                textStyle = MaterialTheme.typography.bodyMedium.copy(color = MaterialTheme.colorScheme.onSurface, fontFamily = composerFontFamily),
                                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                            )
                            if (note.isEmpty()) Text(stringResource(R.string.chat_learning_note_placeholder), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f))
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NolaRadius.sm)).toggleable(value = appliesToFuture, role = Role.Switch, onValueChange = { appliesToFuture = it }),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(stringResource(R.string.chat_learning_future), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                            Text(stringResource(R.string.chat_learning_future_detail), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        NolaSwitch(checked = appliesToFuture, onCheckedChange = null)
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                        TextButton(onClick = requestBackToActions) { Text(stringResource(R.string.chat_learning_cancel)) }
                        TextButton(onClick = {
                            val detail = note.trim()
                            onSaveLearning?.invoke(if (detail.isEmpty()) defaultStatement else "$defaultStatement $detail", appliesToFuture)
                        }) { Text(stringResource(R.string.chat_learning_save), fontWeight = FontWeight.SemiBold) }
                    }
                }
            }
        }
    }
}

@Composable
private fun ChatMessageActionRow(icon: ImageVector, title: String, tint: Color = MaterialTheme.colorScheme.onSurface, onClick: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(NolaRadius.md)).clickable(onClick = onClick).padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(44.dp).clip(CircleShape).background(tint.copy(alpha = 0.09f)), contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(17.dp), tint = tint)
        }
        Text(title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, color = tint)
    }
}

private enum class ChatLearningFocus(
    @StringRes val titleRes: Int,
    @StringRes val statementRes: Int
) {
    Concise(R.string.chat_learning_focus_concise, R.string.chat_learning_statement_concise),
    Detailed(R.string.chat_learning_focus_detailed, R.string.chat_learning_statement_detailed),
    Tone(R.string.chat_learning_focus_tone, R.string.chat_learning_statement_tone),
    Context(R.string.chat_learning_focus_context, R.string.chat_learning_statement_context),
    Correction(R.string.chat_learning_focus_correction, R.string.chat_learning_statement_correction)
}

private fun recordLearningFeedback(intelligence: PersonalIntelligenceCore, message: ConversationMessage, statement: String, appliesToFuture: Boolean) {
    val eventID = UUID.randomUUID().toString()
    val semanticKey = "user-preference-${statement.lowercase().hashCode()}"
    intelligence.ingest(IntelligenceIngestRequest(
        events = listOf(IntelligenceEvent(
            id = eventID, source = "user_feedback", kind = "response_correction", subject = message.id, summary = statement,
            importance = 0.9, confidence = 1.0, tags = listOf("user_confirmed", if (appliesToFuture) "future_preference" else "answer_feedback"),
            dedupe_key = semanticKey.takeIf { appliesToFuture },
        )),
        memory_candidates = if (appliesToFuture) listOf(IntelligenceMemoryCandidate(
            semantic_key = semanticKey, kind = "procedural", statement = statement, confidence = 1.0,
            source_event_ids = listOf(eventID), tags = listOf("user_confirmed", "response_preference"),
        )) else emptyList(),
        outcomes = listOf(IntelligenceTaskOutcome(
            task_type = "conversation_response", route = "chat", model = message.meta?.get("model") ?: "unknown", success = true, user_corrected = true,
        )),
    ))
}

@Composable
private fun AnswerContextFooter(message: ConversationMessage) {
    val basis = remember(message.meta) { message.meta?.get("nola.answerBasis").orEmpty().split(',').map(String::trim).filter(String::isNotEmpty).distinct() }
    val learnedCount = message.meta?.get("nola.learnedCount")?.toIntOrNull() ?: 0
    if (basis.isEmpty() && learnedCount == 0) return
    var expanded by remember(message.id) { mutableStateOf(false) }
    var showPersonalIntelligence by remember(message.id) { mutableStateOf(false) }
    val sourceLabels = listOfNotNull(
        stringResource(R.string.chat_answer_source_file).takeIf { "file" in basis },
        stringResource(R.string.chat_answer_source_memory).takeIf { "memory" in basis },
        stringResource(R.string.chat_answer_source_knowledge).takeIf { "knowledge" in basis },
        stringResource(R.string.chat_answer_source_skills).takeIf { "skills" in basis },
        stringResource(R.string.chat_answer_source_tools).takeIf { "tools" in basis },
    )
    Column(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp)) {
        @OptIn(ExperimentalLayoutApi::class)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (sourceLabels.isNotEmpty()) {
                AnswerContextPill(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.045f), onClick = { expanded = !expanded }) {
                    Icon(NolaIcons.File, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(sourceLabels.joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Icon(if (expanded) NolaIcons.ChevronUp else NolaIcons.ChevronDown, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (learnedCount > 0) {
                AnswerContextPill(MaterialTheme.colorScheme.primary.copy(alpha = 0.08f), onClick = { showPersonalIntelligence = true }) {
                    Icon(NolaIcons.Check, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.primary)
                    Text(stringResource(R.string.chat_answer_memory_updates, learnedCount), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                }
            }
        }
        AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(), exit = nolaDisclosureExit()) {
            Column(Modifier.fillMaxWidth().padding(top = 7.dp).clip(RoundedCornerShape(NolaRadius.md)).background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.035f)).padding(11.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(stringResource(R.string.chat_answer_basis_detail), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                sourceLabels.forEach { Text("• $it", style = MaterialTheme.typography.labelMedium) }
                message.meta?.get("nola.learnedPreview")?.takeIf(String::isNotBlank)?.let {
                    Text("“$it”", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
    if (showPersonalIntelligence) PersonalIntelligenceDialog(onDismiss = { showPersonalIntelligence = false })
}

@Composable
internal fun HostToolTimeline(
    events: List<HostAgentToolEvent>, modifier: Modifier = Modifier,
    activityDisclosure: MutableState<CanonicalActivityDisclosureChoices> = rememberActivityChoices("", events.firstOrNull()?.id.orEmpty()),
    interaction: ConversationProjectionV1.ActivityState? = null,
) {
    if (events.isEmpty()) return
    CanonicalActivityCards(emptyList(), events.any { it.hasUnfinishedStatus() }, activityDisclosure.value,
        { activityDisclosure.value = it }, {}, hostEvents = events, interaction = interaction, modifier = modifier)
}

@Composable
internal fun HostToolDetails(
    events: List<HostAgentToolEvent>, choices: CanonicalActivityDisclosureChoices,
    single: Boolean, onChoicesChanged: (CanonicalActivityDisclosureChoices) -> Unit,
) {
    events.forEach { tool ->
        key(tool.id) {
            if (tool.isCompactionStatus()) {
                if (!tool.hasUnfinishedStatus()) {
                    ReplyActivityLine(ReplyActivityLabel(LocalContext.current.hostCompactionLabel(tool)))
                }
            } else {
                val details = single || tool.id in choices.detailsCallIds
                HostToolEventRow(tool, details, showHeader = !single) { onChoicesChanged(choices.details(tool.id, !details)) }
            }
        }
    }
}

internal fun HostAgentToolEvent.isCompactionStatus(): Boolean =
    toolName == COMPACTION_STATUS && !error && !sensitive &&
        hostToolStatusStringRes(status, error) in setOf(R.string.chat_host_tool_status_running, R.string.chat_host_tool_status_succeeded)

@Composable
private fun HostToolEventRow(tool: HostAgentToolEvent, expanded: Boolean, showHeader: Boolean, onToggle: () -> Unit) {
    HostToolCard(
        toolName = tool.toolName, status = tool.status, expanded = expanded, onToggle = onToggle, showHeader = showHeader,
        argsPreview = tool.argsPreview.ifBlank { tool.args.entries.joinToString("\n") { (k, v) -> "$k: $v" } },
        resultSummary = tool.resultSummary, detailPreview = tool.detailPreview, fullOutputRef = tool.fullOutputRef,
        recovery = tool.recovery, nextAction = tool.nextAction, screenshotUrl = tool.screenshotUrl, finalUrl = tool.finalUrl,
        pageTitle = tool.pageTitle, downloadUrl = tool.downloadUrl, downloadFilename = tool.downloadFilename,
        screenshotWarning = tool.screenshotWarning, sensitive = tool.sensitive, error = tool.error, modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
fun StreamingText(text: String, isStreaming: Boolean, revealOnFirstComposition: Boolean = false, modifier: Modifier = Modifier) {
    SmoothStreamingMarkdownRenderer(
        text = text,
        modifier = modifier.testTag(CHAT_STREAMING_MARKDOWN_TEST_TAG).semantics { chatStreamingMarkdownSource = text },
        isStreaming = isStreaming, revealOnFirstComposition = revealOnFirstComposition,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun V2WorkspaceReviewSheet(
    review: V2WorkspaceReviewState,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    com.nola.ui.components.NolaModalBottomSheet(onDismissRequest = onDismiss) {
        val context = LocalContext.current
        val muted = MaterialTheme.colorScheme.onSurfaceVariant
        val opened = remember { OpenedChanges() }
        val changes = review.changes?.takeIf { it.count > 0 }
        val inset = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp)
        LazyColumn(Modifier.fillMaxWidth().navigationBarsPadding().testTag("chat.v2.workspace_review.sheet"), contentPadding = PaddingValues(bottom = 20.dp)) {
            item(key = "head") {
                Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(stringResource(R.string.chat_v2_workspace_review), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            val folder = review.workspaceRoot.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')
                            val line = listOf(folder, changes?.summary.orEmpty()).filter(String::isNotBlank).joinToString(" · ")
                            Text(line, Modifier.weight(1f, fill = false).alignByBaseline(), style = MaterialTheme.typography.bodySmall, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (changes != null) LineCounts(changes.added, changes.removed, Modifier.alignByBaseline())
                        }
                    }
                    IconButton(onClick = onRefresh, enabled = !review.loading) { Icon(NolaIcons.Refresh, stringResource(R.string.common_refresh), Modifier.size(18.dp)) }
                }
                // Its place is kept, so that reading again does not move the list.
                Box(Modifier.fillMaxWidth().padding(top = 8.dp).height(2.dp)) { if (review.loading) LinearProgressIndicator(Modifier.fillMaxSize()) }
            }
            review.error?.let { item { Text(it, inset, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error) } }
            if (changes != null) changedFiles(changes.groups, opened)
            else if (review.patches.isNotBlank()) items(diffBlocks(review.patches), key = { "patch:${it.first}" }) { DiffText(it.second) }
            else if (review.files.isNotEmpty()) items(review.files, key = { "file:${it.path}" }) { file ->
                Row(Modifier.fillMaxWidth().heightIn(min = 44.dp).padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(if (file.isFolder) NolaIcons.Folder else NolaIcons.File, null, Modifier.size(16.dp), tint = muted)
                    Text(file.path, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    file.size?.takeUnless { file.isFolder }?.let { Text(android.text.format.Formatter.formatShortFileSize(context, it), style = MaterialTheme.typography.labelSmall, color = muted) }
                }
            } else if (!review.loading && review.error == null) item { Text(stringResource(R.string.chat_v2_workspace_review_empty), inset, style = MaterialTheme.typography.bodyMedium, color = muted) }
            if (review.truncated) item { Text(stringResource(R.string.chat_v2_workspace_review_truncated), inset, style = MaterialTheme.typography.bodySmall, color = muted) }
        }
    }
}

@Composable
private fun ChatMenuDivider() {
    HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp), color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
}

@Composable
private fun MessageActionIconButton(
    icon: ImageVector,
    contentDescription: String,
    tag: String,
    enabled: Boolean = true,
    tint: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onClick: () -> Unit,
) {
    IconButton(enabled = enabled, onClick = onClick, modifier = Modifier.size(48.dp).testTag(tag)) {
        Icon(icon, contentDescription, Modifier.size(18.dp), tint = tint)
    }
}

@Composable
private fun TopBarActionIconButton(label: String, testTag: String, onClick: () -> Unit, content: @Composable BoxScope.() -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    NolaIconButton(label = label, onClick = onClick, interactionSource = interaction,
        modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag(testTag)) {
        Box(Modifier.size(42.dp).nolaTactilePress(interactionSource = interaction), contentAlignment = Alignment.Center) { content() }
    }
}

@Composable
private fun ComposerCompletionPopup(
    state: androidx.compose.foundation.lazy.LazyListState = rememberLazyListState(),
    content: androidx.compose.foundation.lazy.LazyListScope.() -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxWidth().heightIn(max = 180.dp).padding(horizontal = 16.dp, vertical = 4.dp)
            .clip(RoundedCornerShape(NolaRadius.card)).background(MaterialTheme.colorScheme.surface)
            .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(NolaRadius.card)),
        state = state,
        contentPadding = PaddingValues(6.dp),
        content = content,
    )
}

@Composable
private fun ComposerCompletionRow(
    selected: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
    content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    Row(
        modifier = modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(NolaRadius.control))
            .background(if (selected) MaterialTheme.colorScheme.primaryContainer else Color.Transparent)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}

@Composable
private fun AnswerContextPill(background: Color, onClick: () -> Unit, content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    Row(
        modifier = Modifier.clip(RoundedCornerShape(NolaRadius.pill)).background(background)
            .clickable(role = Role.Button, onClick = onClick).heightIn(min = 48.dp).padding(horizontal = 9.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        content = content,
    )
}

@Composable
private fun ComposerToolbarPill(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    labelColor: Color = MaterialTheme.colorScheme.onSurface,
    containerColor: Color = Color.Transparent,
    border: BorderStroke? = null,
    maxLabelWidth: androidx.compose.ui.unit.Dp = 132.dp,
    showChevron: Boolean = false,
    leading: @Composable () -> Unit,
) {
    Surface(onClick = onClick, shape = RoundedCornerShape(NolaRadius.pill), color = containerColor, border = border, modifier = modifier) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            leading()
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = labelColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = if (maxLabelWidth != androidx.compose.ui.unit.Dp.Unspecified) Modifier.widthIn(max = maxLabelWidth) else Modifier,
            )
            if (showChevron) {
                Icon(NolaIcons.ChevronDown, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp))
            }
        }
    }
}

@Composable
private fun ConversationBackGestureHandler(
    canHandleBack: Boolean,
    navigationState: SeekableTransitionState<Boolean>,
    onNavigateBack: () -> Unit,
) {
    // Isolate WindowInsets.ime read in a zero-UI composable so keyboard
    // animations do not trigger full-screen ChatScreen recomposition.
    val keyboardVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    PredictiveBackHandler(enabled = canHandleBack && !keyboardVisible) { events ->
        try {
            events.collect { event ->
                navigationState.seekTo(event.progress, true)
            }
            onNavigateBack()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            kotlinx.coroutines.withContext(kotlinx.coroutines.NonCancellable) {
                navigationState.animateTo(false)
            }
            throw cancelled
        }
    }
}
