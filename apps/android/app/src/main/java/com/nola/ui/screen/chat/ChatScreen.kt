@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.nola.ui.screen.chat

import com.nola.util.DiagnosticLog as Log
import com.nola.core.NolaJson
import com.nola.ui.components.dismissImeOnBlankTap
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.material3.Surface
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import com.nola.ui.components.NolaBadge
import com.nola.ui.components.NolaCard
import com.nola.ui.components.NolaIconButton
import androidx.activity.compose.BackHandler
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.SeekableTransitionState
import androidx.compose.animation.core.rememberTransition
import com.nola.ui.components.HostToolVisualKind
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role

import android.content.Intent
import android.content.ClipData
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.Security
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.togetherWith
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitLongPressOrCancellation
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.NorthEast
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.QuestionAnswer
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import com.nola.ui.components.NolaSwitch
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalConfiguration
import com.nola.ui.components.nolaPageGutter
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.annotation.StringRes
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.nola.R
import com.nola.core.AndroidAgentPermissionAction
import com.nola.ui.components.rememberNolaHaptics
import com.nola.core.IntelligenceEvent
import com.nola.core.IntelligenceIngestRequest
import com.nola.core.IntelligenceMemoryCandidate
import com.nola.core.IntelligenceTaskOutcome
import com.nola.core.AgentCoreTaskHandle
import com.nola.core.AgentCoreTaskGuidanceQueue
import com.nola.core.AgentCoreTaskKind
import com.nola.core.AgentCoreTaskState
import com.nola.core.AgentCoreSkillRun
import com.nola.core.AgentCoreSkillRunStatus
import com.nola.core.PersonalIntelligenceCore
import com.nola.data.health.AndroidHealthDataSource
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ContextUsage
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.ConversationTitlePresentationPolicy
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.AnswerSource
import com.nola.domain.model.decodeHostToolEventsFromMeta
import com.nola.domain.projection.CONVERSATION_SURFACE_CURRENT_TOOL_CALL_META_KEY
import com.nola.domain.projection.CONVERSATION_SURFACE_LIVE_META_KEY
import com.nola.domain.projection.CompactionSourceNavigator
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.decodeAnswerSourcesFromMeta
import com.nola.domain.model.decodeAgentThinkingFromMeta
import com.nola.ui.components.HostToolCard
import com.nola.ui.components.NolaAlertDialog
import com.nola.ui.components.NolaColors
import com.nola.ui.components.NolaDialogTokens
import com.nola.ui.components.nolaFlatButtonElevation
import com.nola.ui.components.nolaPrimaryButtonBorder
import com.nola.ui.components.nolaPrimaryButtonColors
import com.nola.ui.theme.nolaGlassSurface
import com.nola.ui.theme.nolaSurface
import com.nola.ui.components.NolaMotion
import com.nola.ui.components.NolaRadius
import com.nola.ui.components.NolaSpacing
import com.nola.ui.components.PermissionDialog
import com.nola.ui.components.hostToolDisplayName
import com.nola.ui.components.SmoothStreamingMarkdownRenderer
import com.nola.ui.components.ThinkingBlock
import com.nola.ui.components.nolaDisclosureEnter
import com.nola.ui.components.nolaDisclosureExit
import com.nola.ui.components.nolaTactilePress
import com.nola.ui.components.rememberReduceMotionEnabled
import com.nola.ui.screen.intelligence.IntelligenceEntryKind
import com.nola.ui.screen.intelligence.IntelligenceViewModel
import kotlinx.coroutines.launch
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

const val CHAT_STREAMING_MARKDOWN_TEST_TAG = "chat.streaming.markdown"
const val CHAT_MESSAGE_TEST_TAG_PREFIX = "chat.message."
const val CHAT_TRANSCRIPT_TAIL_TEST_TAG = "chat.transcript.tail"
val ChatTranscriptMessageIds = androidx.compose.ui.semantics.SemanticsPropertyKey<List<String>>("ChatTranscriptMessageIds")
val ChatStreamingMarkdownSourceKey = SemanticsPropertyKey<String>("ChatStreamingMarkdownSource")
var SemanticsPropertyReceiver.chatStreamingMarkdownSource by ChatStreamingMarkdownSourceKey
val ChatComposerGenerationActiveKey = SemanticsPropertyKey<Boolean>("ChatComposerGenerationActive")
var SemanticsPropertyReceiver.chatComposerGenerationActive by ChatComposerGenerationActiveKey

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
    val editDraft by viewModel.messageEditDraft.collectAsStateWithLifecycle()
    val availableExperts by viewModel.conversationAgentDirectory.collectAsStateWithLifecycle()
    editDraft?.let { MessageEditDialog(it, viewModel::updateMessageEditText,
        viewModel::submitMessageEdit, viewModel::cancelMessageEdit, availableExperts?.agents.orEmpty(),
        viewModel::prepareExpertPicker, viewModel::inlineMentionCandidate) }

    val expertReplyProjections by viewModel.conversationExpertReplies.collectAsStateWithLifecycle()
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
    val navigationFocusManager = androidx.compose.ui.platform.LocalFocusManager.current
    val navigationKeyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    fun dismissNavigationKeyboard() {
        navigationFocusManager.clearFocus()
        navigationKeyboard?.hide()
    }
    val composerDrafts = viewModel.composerDrafts
    val composerDraft = composerDrafts.forConversation(state.conversationId)
    // A positive revision is presentation readiness from the canonical load,
    // not an authorization grant. Existing active Runs keep editable drafts.
    val presentationReady = state.conversationId == null || state.configurationRevision > 0
    val stopRecoveredRun: (() -> Unit)? = when {
        state.processingState != ProcessingState.AwaitingRecovery -> null
        state.currentModel?.source == ModelInfo.ModelSource.WebHost -> state.activeResponseId?.let { responseId ->
            { viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), responseId) }
        }
        state.unknownEffectRecovery == null && state.pendingCommandId == null && state.executionHostBinding == null ->
            state.conversationId?.let { owner -> state.activeTurnId?.let { run -> { viewModel.stopRecoveredDeviceRun(owner, run) } } }
        else -> null
    }
    val draftWritable = presentationReady && !composerDraft.loading.value && !composerDrafts.initializing.value &&
        composerDraft.persistenceError.value == null && state.pendingExpertHostAdmission == null && state.expertHostConfirmationStatus == null
    fun hasCurrentDraftScope(): Boolean {
        val latest = viewModel.uiState.value
        return (latest.conversationId == null || latest.configurationRevision > 0) &&
            latest.executionHostBinding == state.executionHostBinding &&
            composerDrafts.forConversation(latest.conversationId) === composerDraft
    }
    fun canMutateDraft(): Boolean {
        val latest = viewModel.uiState.value
        return hasCurrentDraftScope() && !composerDraft.loading.value && !composerDrafts.initializing.value && composerDraft.persistenceError.value == null &&
            latest.pendingExpertHostAdmission == null && latest.expertHostConfirmationStatus == null
    }
    val composerFocus = remember(composerDraft) { FocusRequester() }
    fun focusComposer() {
        composerFocus.requestFocus()
        navigationKeyboard?.show()
    }
    val retryMessage = if (state.error != null) state.messages.lastOrNull { it.role == ChatRole.user && it.text.isNotEmpty() } else null
    var inputText by composerDraft.text
    val accessOwner = composerDrafts.ownerKey(state.conversationId)
    var showModelMenu by remember(accessOwner) { mutableStateOf(false) }
    var showAccess by rememberSaveable(accessOwner, state.executionHostBinding, state.currentModel?.source) { mutableStateOf(false) }
    var showIMSearch by rememberSaveable { mutableStateOf(false) }
    var imSearch by rememberSaveable { mutableStateOf("") }
    var pendingScrollToMessageId by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var scrollToBottomNonce by remember(state.conversationId) { mutableIntStateOf(0) }
    var showActions by remember { mutableStateOf(false) }
    var renameTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var renameDraft by rememberSaveable { mutableStateOf("") }
    var v2EditTargetId by rememberSaveable(state.conversationId) { mutableStateOf<String?>(null) }
    var v2EditDraft by rememberSaveable(state.conversationId) { mutableStateOf("") }
    val v2EditTarget = v2EditTargetId?.let { id -> state.messages.firstOrNull { it.id == id } }
    var showExecutionBackendMenu by remember { mutableStateOf(false) }
    var showHostWorkspaceSheet by rememberSaveable(state.conversationId) { mutableStateOf(false) }
    var hostSheetInitialTab by rememberSaveable(state.conversationId) { mutableIntStateOf(0) }
    // Opening an inspector is navigation within this conversation. Its panel reloads
    // the authoritative content when the asynchronous Host binding becomes available.
    var inspector by rememberSaveable(state.conversationId) { mutableStateOf<ConversationInspector?>(null) }
    var initialGoalObjective by rememberSaveable(state.conversationId) { mutableStateOf("") }
    var inspectorPreview by remember(state.conversationId) { mutableStateOf<AndroidInlinePreviewRequest?>(null) }
    val showMoreSettings = inspector == ConversationInspector.Settings
    var showContextSheet by rememberSaveable { mutableStateOf(ContextDisplayMode.Context) }
    var showContextSheetOpen by rememberSaveable(state.conversationId, state.executionHostBinding) { mutableStateOf(false) }
    var showConversations by rememberSaveable { mutableStateOf(true) }
    fun setShowConversations(show: Boolean) {
        showConversations = show
        onDetailVisibilityChanged(!show)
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
                androidx.compose.material3.OutlinedTextField(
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
    LaunchedEffect(requestedConversationId, requestedNewConversation) {
        if (requestedNewConversation) {
            dismissNavigationKeyboard()
            viewModel.newConversation()
            setShowConversations(false)
            onRequestedConversationConsumed()
        } else requestedConversationId?.let { owner ->
            dismissNavigationKeyboard()
            viewModel.loadConversation(owner)
            setShowConversations(false)
            onRequestedConversationConsumed()
        }
    }
    LaunchedEffect(showConversations) { onDetailVisibilityChanged(!showConversations) }
    var conversationSearch by rememberSaveable { mutableStateOf("") }
    val conversationListState = androidx.compose.foundation.lazy.rememberLazyListState()
    val conversationListError by viewModel.conversationListError.collectAsStateWithLifecycle()
    val conversationCatalog by viewModel.conversationCatalog.collectAsStateWithLifecycle()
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
    var colorEditingExpertId by rememberSaveable { mutableStateOf<String?>(null) }
    val inlineMentions = composerDraft.mentions
    val selectedExpertIds = inlineMentions.map { it.agentId }.toSet()
    val pickerMembers by viewModel.pickerMembers.collectAsStateWithLifecycle()
    var editor by remember(composerDraft) { mutableStateOf(TextFieldValue(inputText, TextRange(composerDraft.caret ?: inputText.length))) }
    val editorValue = if (editor.text == inputText) editor else TextFieldValue(inputText, TextRange((composerDraft.caret ?: inputText.length).coerceIn(0, inputText.length)))
    fun applyEdit(edit: MentionEdit) {
        editor = edit.value
        composerDraft.caret = edit.value.selection.end
        composerDraft.setContent(edit.value.text, edit.mentions)
    }
    var undoMention by remember(composerDraft) { mutableStateOf<Pair<MentionEdit, MentionEdit>?>(null) }
    val resumableExpertMessages by viewModel.resumableExpertMessages.collectAsStateWithLifecycle()
    val resumingExpertMessage by viewModel.resumingExpertMessage.collectAsStateWithLifecycle()
    var mentionFocused by remember(state.conversationId) { mutableStateOf(false) }
    var mentionDismissed by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var mentionIndex by remember(state.conversationId) { mutableIntStateOf(0) }
    val queryRange = expertQuery(editorValue, inlineMentions)
    val mentionQuery = queryRange?.text
    var mentionDirectoryReady by remember(composerDraft) { mutableStateOf(false) }
    val mentionCandidates = remember(availableExperts, expertSourceAvailable, mentionDirectoryReady, mentionQuery, pickerMembers) {
        if (!expertSourceAvailable || !mentionDirectoryReady) emptyList()
        else availableExperts?.agents.orEmpty().filter {
            it.availability == "active" && (it.name.contains(mentionQuery.orEmpty(), ignoreCase = true) ||
                it.description.contains(mentionQuery.orEmpty(), ignoreCase = true))
        }.sortedByDescending { it.id in pickerMembers }
    }
    val mentionDetailsById = remember(availableExperts) { mentionDescriptions(availableExperts?.agents.orEmpty()) }
    val mentionsVisible = mentionFocused && mentionQuery != null && mentionDismissed != inputText &&
        (' ' !in mentionQuery || mentionCandidates.isNotEmpty())
    val context = LocalContext.current
    var commandError by remember(state.conversationId) { mutableStateOf<String?>(null) }
    var commandDismissed by remember(state.conversationId) { mutableStateOf<String?>(null) }
    val commandQuery = ComposerCommand.query(inputText)
    var commandIndex by remember(state.conversationId, commandQuery) { mutableIntStateOf(0) }
    val commandCandidates = remember(commandQuery, context) {
        if (commandQuery == null) emptyList()
        else ComposerCommand.entries.filter {
            it.name.startsWith(commandQuery) || context.getString(it.label).contains(commandQuery, ignoreCase = true)
        }
    }
    val commandsVisible = mentionFocused && commandQuery != null && commandDismissed != inputText
    fun openExpertPicker() {
        scope.launch {
            if (viewModel.prepareExpertPicker()) { expertSourceAvailable = true; showExpertManagement = false; showExpertPicker = true }
        }
    }
    LaunchedEffect(state.conversationId, state.configurationRevision, state.executionHostBinding) {
        expertSourceAvailable = false
        val id = state.conversationId
        if (id == null) { expertSourceAvailable = true; return@LaunchedEffect }
        expertSourceAvailable = try { viewModel.canReadExpertSource(id) }
        catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (_: Exception) { false }
        if (!expertSourceAvailable && !showExpertManagement) showExpertPicker = false
    }
    fun completeCommand(command: ComposerCommand) {
        if (!canMutateDraft()) return
        val completed = "/${command.name} "
        applyEdit(MentionEdit(TextFieldValue(completed, TextRange(completed.length)), emptyList()))
        undoMention = null
        commandError = null
    }
    fun executeCommand(): Boolean {
        if (!canMutateDraft()) return false
        val parsed = ComposerCommand.parse(inputText) ?: return false
        val command = parsed.first
        if (command == null) { commandError = context.getString(R.string.composer_command_invalid); return true }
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
            ComposerCommand.plan -> onOpenPlans()
            ComposerCommand.goal -> {
                initialGoalObjective = parsed.second.trim()
                inspector = ConversationInspector.Progress
            }
            ComposerCommand.compact -> scope.launch { viewModel.compactNow() }
            ComposerCommand.search -> { conversationSearch = parsed.second; showConversations = true; dismissNavigationKeyboard() }
            ComposerCommand.stop -> if (state.processingState.isGenerating) {
                viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
            } else if (state.hostGoalInProgress) {
                inspector = ConversationInspector.Progress
            }
            ComposerCommand.help -> inputText = "/"
        }
        return true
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

    var attachments by composerDraft.attachments
    var attachmentMessage by composerDraft.notice
    var isImportingAttachments by composerDraft.importing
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
    val actionMessage = actionMessageId?.let { id -> state.messages.firstOrNull { it.id == id } }
    val transcriptStates = rememberSaveableStateHolder()
    val isWebHostModel = state.currentModel?.source == ModelInfo.ModelSource.WebHost
    fun importAttachmentUris(uris: List<Uri>, target: ConversationComposerDraft = composerDraft) {
        if (uris.isEmpty()) return
        var attachments by target.attachments
        var attachmentMessage by target.notice
        var isImportingAttachments by target.importing
        isImportingAttachments = true
        attachmentMessage = context.getString(R.string.chat_attachment_importing)
        scope.launch {
            try {
                val result = attachmentImporter.import(
                    AndroidAttachmentImportRequest(
                        uris = uris,
                        hostDocumentParser = if (isWebHostModel) viewModel::parseDocumentAttachmentOnHost else null,
                    )
                )
                val merged = attachments + result.attachments
                attachments = merged.takeLast(MAX_CHAT_ATTACHMENTS)
                attachmentMessage = when {
                    result.attachments.isEmpty() -> context.getString(
                        R.string.chat_attachment_import_failed,
                    )
                    result.failedCount > 0 -> context.getString(
                        R.string.chat_attachment_partial_failure,
                        result.failedCount,
                    )
                    merged.size > MAX_CHAT_ATTACHMENTS -> context.getString(
                        R.string.chat_attachment_limit,
                    )
                    else -> null
                }
            } finally {
                isImportingAttachments = false
            }
        }
    }
    val attachmentPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        val target = composerDrafts.consumePicker()
        if (target != null) importAttachmentUris(uris, target)
    }
    val agentRuntimePermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { grants ->
        val action = viewModel.consumeLaunchedAgentPermission(
            AndroidAgentPermissionAction.RuntimePermissions::class.java
        )
        if (action != null) {
            viewModel.completeLocalRuntimePermission(action.requestId, grants)
            val activity = context.permissionRecoveryActivity()
            if (activity != null && requiresRuntimePermissionSettings(grants) {
                    androidx.core.app.ActivityCompat.shouldShowRequestPermissionRationale(activity, it)
                }) showRuntimePermissionSettings = true
        }
    }
    val agentDocumentLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        val action = viewModel.consumeLaunchedAgentPermission(
            AndroidAgentPermissionAction.OpenDocument::class.java
        )
        if (action != null) {
            viewModel.completeLocalScopedResource(action.requestId, uri, action.write)
        }
    }
    val agentPhotoLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.PickVisualMedia()
    ) { uri ->
        val action = viewModel.consumeLaunchedAgentPermission(
            AndroidAgentPermissionAction.PickVisualMedia::class.java
        )
        if (action != null) {
            viewModel.completeLocalScopedResource(
                requestId = action.requestId,
                uri = uri,
                write = false,
                persistable = false
            )
        }
    }
    var healthSelection by remember { mutableStateOf<kotlinx.coroutines.CompletableDeferred<Boolean>?>(null) }
    val sourceHealthLauncher = rememberLauncherForActivityResult(AndroidHealthDataSource.permissionContract()) { granted ->
        healthSelection?.complete(granted.any(AndroidHealthDataSource.readPermissions::contains))
    }
    DisposableEffect(accessOwner) {
        onDispose { healthSelection?.cancel() }
    }
    val requestSourceHealth: suspend () -> Boolean = {
        check(healthSelection == null)
        val result = kotlinx.coroutines.CompletableDeferred<Boolean>()
        healthSelection = result
        try {
            sourceHealthLauncher.launch(AndroidHealthDataSource.readPermissions)
            result.await()
        } finally {
            healthSelection = null
        }
    }
    val agentHealthLauncher = rememberLauncherForActivityResult(
        AndroidHealthDataSource.permissionContract()
    ) { granted ->
        val action = viewModel.consumeLaunchedAgentPermission(
            AndroidAgentPermissionAction.HealthConnect::class.java
        )
        if (action != null) {
            viewModel.completeLocalHealthPermission(
                action.requestId,
                granted.any(AndroidHealthDataSource.readPermissions::contains)
            )
        }
    }

    val visiblePermissionAction = state.agentPermissionAction ?: expertReplies.values.flatten().firstNotNullOfOrNull { it.permissionAction }
    LaunchedEffect(visiblePermissionAction?.requestId) {
        val action = visiblePermissionAction ?: return@LaunchedEffect
        if (!viewModel.beginLaunchedAgentPermission(action)) return@LaunchedEffect
        try {
            when (action) {
                is AndroidAgentPermissionAction.RuntimePermissions -> {
                    agentRuntimePermissionLauncher.launch(action.permissions.toTypedArray())
                }
                is AndroidAgentPermissionAction.OpenDocument -> {
                    agentDocumentLauncher.launch(action.mimeTypes.toTypedArray())
                }
                is AndroidAgentPermissionAction.PickVisualMedia -> {
                    agentPhotoLauncher.launch(
                        PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                    )
                }
                is AndroidAgentPermissionAction.HealthConnect -> {
                    agentHealthLauncher.launch(AndroidHealthDataSource.readPermissions)
                }
                else -> viewModel.clearLaunchedAgentPermission(action.requestId)
            }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            viewModel.clearLaunchedAgentPermission(action.requestId)
            when (action) {
                is AndroidAgentPermissionAction.RuntimePermissions ->
                    viewModel.completeLocalRuntimePermission(action.requestId, emptyMap())
                is AndroidAgentPermissionAction.OpenDocument ->
                    viewModel.completeLocalScopedResource(action.requestId, null, action.write)
                is AndroidAgentPermissionAction.PickVisualMedia ->
                    viewModel.completeLocalScopedResource(
                        requestId = action.requestId,
                        uri = null,
                        write = false,
                        persistable = false,
                    )
                is AndroidAgentPermissionAction.HealthConnect ->
                    viewModel.completeLocalHealthPermission(action.requestId, false)
                else -> Unit
            }
        }
    }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        viewModel.loadAvailableModels()
        viewModel.onConversationForeground()
    }

    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { viewModel.onConversationBackground() }

    BackHandler(enabled = inspector != null || showExpertPicker || showContextSheetOpen) {
        when {
            showContextSheetOpen -> showContextSheetOpen = false
            inspector != null -> inspector = null
            showExpertPicker -> if (showExpertManagement && expertSourceAvailable) showExpertManagement = false else { showExpertManagement = false; showExpertPicker = false }
            else -> { dismissNavigationKeyboard(); viewModel.loadConversations(); setShowConversations(true) }
        }
    }

    availableExperts?.agents?.firstOrNull { it.id == colorEditingExpertId }?.let { agent ->
        ExpertBubbleColorEditor(agentId = agent.id, name = agent.name, onDismiss = { colorEditingExpertId = null })
    }

    if (showExpertPicker) {
        ModalBottomSheet(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { showExpertPicker = false; showExpertManagement = false },
            containerColor = NolaDialogTokens.containerColor,
            tonalElevation = 0.dp,
            shape = NolaDialogTokens.sheetShape,
            contentWindowInsets = { WindowInsets(0) },
            sheetState = androidx.compose.material3.rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            if (showExpertManagement) {
                ExpertManagementPanel(viewModel, onBack = {
                    showExpertManagement = false
                    if (expertSourceAvailable) viewModel.refreshConversationExperts(restoreSelection = false) else showExpertPicker = false
                })
            } else Column(Modifier.fillMaxWidth().imePadding().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 12.dp)) {
                TextButton(onClick = { showExpertManagement = true }, modifier = Modifier.testTag("chat.experts.manage").heightIn(min = 48.dp)) { Text(stringResource(R.string.expert_manage)) }
                Text(stringResource(R.string.chat_experts), style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.chat_experts_hint), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp, bottom = 12.dp))
                val agents = availableExperts?.agents.orEmpty().filter { expertSourceAvailable && it.availability == "active" }
                if (agents.isEmpty()) {
                    Text(stringResource(R.string.chat_experts_empty), modifier = Modifier.padding(vertical = 20.dp))
                } else {
                    LazyColumn(Modifier.weight(1f, fill = false).testTag("chat.experts.list")) {
                        items(agents, key = { it.id }) { agent ->
                            Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                                val expertSelected = agent.id in selectedExpertIds
                                FilterChip(
                                    selected = expertSelected,
                                    onClick = { selectMention(agent.id, editorValue.selection); showExpertPicker = false },
                                    colors = com.nola.ui.components.nolaChoiceChipColors(),
                                    border = com.nola.ui.components.nolaChoiceChipBorder(selected = expertSelected),
                                    label = { Column {
                                        Text(agent.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        if (!mentionDetailsById[agent.id].isNullOrBlank()) Text(mentionDetailsById[agent.id].orEmpty(), style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    } },
                                    leadingIcon = { Text(agent.name.take(1).uppercase(), fontWeight = FontWeight.Bold) },
                                    modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp)
                                )
                                @OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
                                androidx.compose.foundation.layout.FlowRow(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                                    verticalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    if (pickerMembers[agent.id]?.let { it.agentRevision != agent.revision } == true) {
                                        TextButton(onClick = { viewModel.requestLatestExpert(agent.id) }, modifier = Modifier.heightIn(min = 48.dp)) {
                                            Text(stringResource(R.string.expert_rejoin_action))
                                        }
                                    }
                                    TextButton(onClick = { colorEditingExpertId = agent.id }, modifier = Modifier.heightIn(min = 48.dp)) {
                                        Text(stringResource(R.string.expert_color_action))
                                    }
                                }
                            }
                        }
                    }
                }
                TextButton(onClick = { showExpertPicker = false }, modifier = Modifier.align(Alignment.End).heightIn(min = 48.dp)) {
                    Text(stringResource(R.string.common_done))
                }
            }
        }
    }

    if (inspector != null || showContextSheetOpen) {
        var sheetSaving by remember { mutableStateOf(false) }
        var sheetDirty by remember { mutableStateOf(false) }
        var sheetDismissTick by remember { mutableIntStateOf(0) }
        val requestSheetDismiss = {
            when (com.nola.ui.components.editorDismissDecision(sheetSaving, sheetDirty)) {
                com.nola.ui.components.EditorDismissDecision.Allow -> {
                    inspector = null
                    showContextSheetOpen = false
                }
                com.nola.ui.components.EditorDismissDecision.Busy -> Unit
                com.nola.ui.components.EditorDismissDecision.ConfirmDiscard -> {
                    sheetDismissTick += 1
                }
            }
        }
        val inspectorSheetState = com.nola.ui.components.rememberGuardedEditorSheetState(
            saving = sheetSaving,
            dirty = sheetDirty,
            onDiscardRequested = { sheetDismissTick += 1 },
        )
        ModalBottomSheet(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = requestSheetDismiss,
            containerColor = NolaDialogTokens.containerColor,
            tonalElevation = 0.dp,
            shape = NolaDialogTokens.sheetShape,
            contentWindowInsets = { WindowInsets(0) },
            sheetState = inspectorSheetState,
        ) {
        Box(Modifier.fillMaxWidth().fillMaxHeight(0.92f).imePadding().navigationBarsPadding()) {
        when {
            showContextSheetOpen -> {
                LaunchedEffect(showContextSheetOpen, showContextSheet) {
                    viewModel.refreshDataSourceCatalog()
                }
                val conversation = state.conversations.find { it.id == state.conversationId }
                val convTitle = ConversationTitlePresentationPolicy.displayTitle(
                    conversation?.title,
                    conversation?.id ?: state.conversationId,
                    stringResource(R.string.chat_new_chat),
                )
                ChatContextScreen(
                    displayMode = showContextSheet,
                    conversationId = state.conversationId.orEmpty(),
                    conversationTitle = convTitle,
                    contextUsage = state.contextUsageDetail,
                    sessionMemory = state.sessionMemory,
                    knowledgePoints = state.knowledgePoints,
                    conversationWiki = state.conversationWiki,
                    longTermMemory = state.longTermMemory,
                    userPreferences = state.userPreferences,
                    mcpServers = state.mcpServers,
                    uploadedSkills = state.uploadedSkills,
                    hostUploadedSkills = state.hostUploadedSkills,
                    hostUploadedDocuments = state.hostUploadedDocuments,
                    hostMcpServers = state.hostMcpServers,
                    uploadedDocuments = state.uploadedDocuments,
                    dataSources = state.dataSources,
                    selectedDataSourceIds = state.selectedDataSourceIds,
                    selectableSourceIds = state.selectableSourceIds,
                    onDataSourceEnabledChange = { id, allowed -> viewModel.setConversationDataSourceEnabled(id, allowed, requestSourceHealth) },
                    onDataSourceRestoreDefault = viewModel::restoreConversationDataSourceDefault,
                    onSessionMemoryChange = { viewModel.updateSessionMemory(it) },
                    onConversationKnowledgeChange = { knowledgePoints, wiki ->
                        viewModel.updateConversationKnowledge(knowledgePoints, wiki)
                    },
                    onLongTermMemoryChange = { viewModel.updateLongTermMemory(it) },
                    onUserPreferencesChange = { viewModel.updateUserPreferences(it) },
                    onSkillToggle = { skill, enabled -> viewModel.toggleSkill(skill, enabled) },
                    onSaveSkill = { original, name, description, content -> viewModel.saveSkill(original, name, description, content) },
                    onSkillDelete = { viewModel.deleteSkill(it) },
                    onDocumentAdd = { viewModel.addDocument(it) },
                    onDocumentDelete = { viewModel.deleteDocument(it) },
                    onSaveMemoryProfile = { viewModel.saveMemoryProfile() },
                    onCompact = { viewModel.compactNow() },
                    onReload = { viewModel.reloadContextState() },
                    onSearchMemory = { query -> viewModel.searchMemoryForContext(query) },
                    onDismissGuardStateChange = { saving, dirty ->
                        sheetSaving = saving
                        sheetDirty = dirty
                    },
                    dismissAttemptTick = sheetDismissTick,
                    onBack = { showContextSheetOpen = false }
                )
            }
            inspector == ConversationInspector.Progress -> {
                ConversationProgressPanel(
                    state = state,
                    load = viewModel::loadConversationProgress,
                    pendingControl = viewModel::pendingGoalControl,
                    submitControl = viewModel::submitGoalControl,
                    onClose = {
                        initialGoalObjective = ""
                        inspector = null
                    },
                    discardControl = viewModel::discardPendingGoalControl,
                    initialObjective = initialGoalObjective,
                    expertChildren = { convId ->
                        androidx.compose.runtime.key(convId, state.executionHostBinding) {
                            ExpertChildTree(
                                convId,
                                load = { viewModel.loadExpertChildren(convId, it) },
                                onOpen = {
                                    expertHistoryTarget = it
                                }
                            )
                        }
                    }
                )
            }
            inspector == ConversationInspector.Resources -> {
                ConversationResourcesPanel(
                    state = state,
                    onClose = {
                        inspectorPreview = null
                        inspector = null
                    },
                    selectedPreview = inspectorPreview,
                    onSelectPreview = { inspectorPreview = it },
                )
            }
            showMoreSettings -> {
                ChatMoreSettingsScreen(
                    selectedModel = state.currentModel,
                    contextUsage = state.contextUsageDetail,
                    agentModeEnabled = state.agentMode,
                    permissionMode = state.permissionMode,
                    hybridDeviceToolsEnabled = state.hybridDeviceToolsEnabled,
                    hybridDeviceCapabilities = state.hybridDeviceCapabilities,
                    pairedHostIdentity = state.pairedHostIdentity,
                    autoCompactTriggerPercent = state.autoCompactTriggerPercent,
                    responseStyleOverride = state.responseStyleOverride,
                    uploadedSkills = state.uploadedSkills,
                    hostUploadedSkills = state.hostUploadedSkills,
                    hostUploadedDocuments = state.hostUploadedDocuments,
                    hostMcpServers = state.hostMcpServers,
                    hostComputerUseStatus = state.hostComputerUseStatus,
                    hostNativeBrowserStatus = state.hostNativeBrowserStatus,
                    draftParameters = state.currentParameters,
                    reasoningEfforts = state.availableReasoningEfforts,
                    conversationId = state.conversationId,
                    generationOverride = state.generationOverride,
                    onAgentModeChange = { viewModel.setAgentMode(it) },
                    onPermissionModeChange = { viewModel.savePermissionMode(it) },
                    onHybridDeviceToolsChange = { viewModel.setHybridDeviceToolsEnabled(it) },
                    onHybridDeviceCapabilityChange = { capability, enabled ->
                        viewModel.setHybridDeviceCapability(capability, enabled)
                    },
                    onForgetHostPairing = { viewModel.forgetHostPairing() },
                    onAutoCompactPercentChange = { viewModel.setAutoCompactPercent(it) },
                    onResponseStyleChange = { viewModel.saveResponseStyle(it) },
                    onSaveParameters = { viewModel.saveModelParameters(it) },
                    onSaveGenerationOverride = { viewModel.saveGenerationOverride(it) },
                    onReloadParameters = viewModel::beginParameterEditing,
                    onOpenContextSettings = {
                        viewModel.refreshDataSourceCatalog()
                        showContextSheet = ContextDisplayMode.Context
                        showContextSheetOpen = true
                    },
                    onOpenSkillLibrary = {
                        showContextSheet = ContextDisplayMode.Skills
                        showContextSheetOpen = true
                    },
                    onDismissGuardStateChange = { saving, dirty ->
                        sheetSaving = saving
                        sheetDirty = dirty
                    },
                    dismissAttemptTick = sheetDismissTick,
                    onBack = {
                        viewModel.clearPermissionSaveFailed()
                        inspector = null
                    }
                )
            }
        }
        }
        }
    }


    if (showAccess) key(accessOwner, state.executionHostBinding, state.currentModel?.source) {
        ConversationAccessSheet(
            remote = isWebHostModel || state.executionHostBinding != null,
            agentMode = state.agentMode,
            supportsTools = state.currentModel?.executionCapabilities?.toolCalls == true,
            openModels = { showAccess = false; onOpenModels() },
            load = { viewModel.conversationAccess(accessOwner) },
            change = { group, allowed -> viewModel.conversationAccess(accessOwner, group, allowed) },
            loadSources = { viewModel.conversationAccessSources(accessOwner) },
            changeSource = { id, allowed -> viewModel.conversationAccessSources(accessOwner, id, allowed, requestSourceHealth) },
            openDataSources = {
                showAccess = false
                showContextSheet = ContextDisplayMode.Sources
                showContextSheetOpen = true
            },
            openSettings = {
                showAccess = false
                viewModel.beginParameterEditing()
                inspector = ConversationInspector.Settings
            },
            openHost = { showAccess = false; onOpenHost() },
            dismiss = { showAccess = false },
        )
    }
    if (showIMSearch) {
        ModalBottomSheet(
            modifier = Modifier.dismissImeOnBlankTap(),
            onDismissRequest = { showIMSearch = false },
            containerColor = NolaDialogTokens.containerColor,
            tonalElevation = 0.dp,
            shape = NolaDialogTokens.sheetShape,
            contentWindowInsets = { WindowInsets(0) },
            sheetState = androidx.compose.material3.rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            Column(Modifier.fillMaxWidth().fillMaxHeight(.92f).imePadding().navigationBarsPadding().padding(16.dp)) {
                val query = imSearch.trim()
                val matches = remember(surfaceMessages, query) {
                    if (query.isEmpty()) emptyList()
                    else surfaceMessages.filter { it.text.contains(query, ignoreCase = true) }
                }
                androidx.compose.material3.OutlinedTextField(
                    value = imSearch,
                    onValueChange = { imSearch = it },
                    label = { Text(stringResource(R.string.chat_search_loaded_title)) },
                    singleLine = true,
                    trailingIcon = if (imSearch.isNotEmpty()) {
                        {
                            IconButton(onClick = { imSearch = "" }) {
                                Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.common_dismiss))
                            }
                        }
                    } else null,
                    modifier = Modifier.fillMaxWidth()
                )
                Text(stringResource(R.string.chat_search_loaded_scope), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 12.dp))
                if (query.isNotEmpty() && matches.isEmpty()) {
                    Text(
                        stringResource(R.string.chat_no_search_results),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(vertical = 12.dp)
                    )
                } else {
                    LazyColumn(Modifier.weight(1f, fill = false).heightIn(max = 480.dp)) {
                        items(matches, key = { it.id }) { matched ->
                            Text(
                                matched.text,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(8.dp))
                                    .clickable(role = Role.Button) {
                                        pendingScrollToMessageId = matched.id
                                        showIMSearch = false
                                    }
                                    .heightIn(min = 48.dp)
                                    .padding(horizontal = 8.dp, vertical = 12.dp),
                                style = MaterialTheme.typography.bodyLarge,
                                maxLines = 4,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }

    val navigationReduceMotion = rememberReduceMotionEnabled()
    val navigationDirection = if (androidx.compose.ui.platform.LocalLayoutDirection.current == androidx.compose.ui.unit.LayoutDirection.Rtl) -1 else 1
    val navigationState = remember { SeekableTransitionState(showConversations) }
    val navigationTransition = rememberTransition(navigationState, label = "conversationNavigation")
    LaunchedEffect(showConversations) {
        if (navigationReduceMotion) navigationState.snapTo(showConversations)
        else navigationState.animateTo(showConversations)
    }
    ConversationBackGestureHandler(
        canHandleBack = !showConversations && inspector == null &&
            !showExpertPicker && !showContextSheetOpen && !showActions && !showIMSearch,
        reduceMotion = navigationReduceMotion,
        navigationState = navigationState,
        onNavigateBack = {
            dismissNavigationKeyboard()
            viewModel.loadConversations()
            setShowConversations(true)
        },
    )
    navigationTransition.AnimatedContent(modifier = Modifier.fillMaxSize(), transitionSpec = {
        val movement = tween<androidx.compose.ui.unit.IntOffset>(260, easing = FastOutSlowInEasing)
        val transition = if (navigationReduceMotion) fadeIn(tween(0)) togetherWith fadeOut(tween(0))
        else if (targetState) (slideInHorizontally(movement, initialOffsetX = { -it * navigationDirection / 8 }) + fadeIn(tween(160))) togetherWith
            slideOutHorizontally(movement, targetOffsetX = { it * navigationDirection })
        else slideInHorizontally(movement, initialOffsetX = { it * navigationDirection }) togetherWith
            (slideOutHorizontally(movement, targetOffsetX = { -it * navigationDirection / 8 }) + fadeOut(tween(160)))
        transition.using(null)
    }) { showingList ->
    if (showingList) {
        val pinnedConversationIds by viewModel.pinnedConversationIds.collectAsStateWithLifecycle()
        val archivedConversationIds by viewModel.archivedConversationIds.collectAsStateWithLifecycle()
        ConversationListScreen(
            conversations = conversationCatalog,
            currentConversationId = state.conversationId,
            onConversationSelected = {
                dismissNavigationKeyboard()
                viewModel.loadConversation(it)
                setShowConversations(false)
            },
            onNewConversation = {
                dismissNavigationKeyboard()
                viewModel.newConversation()
                setShowConversations(false)
            },
            onDeleteConversation = { viewModel.deleteConversation(it) },
            onRenameConversation = viewModel::renameConversation,
            pinnedConversationIds = pinnedConversationIds,
            archivedConversationIds = archivedConversationIds,
            onTogglePinConversation = viewModel::toggleConversationPinned,
            onToggleArchiveConversation = viewModel::toggleConversationArchived,
            search = conversationSearch,
            onSearchChange = { conversationSearch = it },
            listState = conversationListState,
            previews = conversationPreviews,
            drafts = conversationCatalog.associate { it.id to composerDrafts.forConversation(it.id).text.value },
            experts = conversationExperts,
            activity = conversationActivity,
            onLoadPreview = viewModel::loadConversationPreview,
            error = conversationListError,
            onRetry = viewModel::loadConversations
        )
    } else {

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(NolaColors.chatBackground)
    ) {
        val conversationTitle = ConversationTitlePresentationPolicy.displayTitle(
            state.conversations.find { it.id == state.conversationId }?.title,
            state.conversationId,
            stringResource(R.string.chat_new_chat)
        )
        val topBarCanvas = MaterialTheme.colorScheme.background
        val statusDotColor = when {
            state.processingState == ProcessingState.AwaitingRecovery -> NolaColors.danger
            isWebHostModel && !state.hostOnline -> NolaColors.danger
            state.permissionRequest != null -> NolaColors.warning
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
            val backInteraction = remember { MutableInteractionSource() }
            NolaIconButton(
                label = stringResource(R.string.common_back),
                onClick = { dismissNavigationKeyboard(); viewModel.loadConversations(); setShowConversations(true) },
                interactionSource = backInteraction,
                modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag("chat.conversation.back")
            ) {
                Box(
                    modifier = Modifier
                        .size(42.dp)
                        .nolaTactilePress(interactionSource = backInteraction)
                        .nolaGlassSurface(radius = NolaRadius.pill, strong = false),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        painterResource(R.drawable.nola_back),
                        contentDescription = stringResource(R.string.common_back),
                        modifier = Modifier.size(18.dp),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }

            Box(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                val titleInteraction = remember { MutableInteractionSource() }
                Row(
                    modifier = Modifier
                        .heightIn(min = 38.dp)
                        .nolaTactilePress(
                            interactionSource = titleInteraction,
                            pressedScale = NolaMotion.tactileRowScale,
                        )
                        .testTag("chat.topbar.title")
                        .nolaGlassSurface(radius = NolaRadius.pill, strong = false)
                        .clickable(
                            interactionSource = titleInteraction,
                            indication = null,
                        ) { showActions = true }
                        .padding(horizontal = 14.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(7.dp)
                            .clip(CircleShape)
                            .background(statusDotColor),
                    )
                    Text(
                        text = when {
                            !presentationReady && state.processingState == ProcessingState.BuildingContext -> stringResource(R.string.chat_loading_conversation)
                            state.permissionRequest != null -> stringResource(R.string.conversations_waiting)
                            state.processingState == ProcessingState.AwaitingRecovery -> stringResource(R.string.chat_awaiting_recovery)
                            else -> conversationTitle
                        },
                        style = MaterialTheme.typography.titleSmall.copy(fontSize = 14.sp, lineHeight = 18.sp),
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            Box {
                val moreInteraction = remember { MutableInteractionSource() }
                NolaIconButton(
                    label = stringResource(R.string.common_more),
                    onClick = { showActions = true },
                    interactionSource = moreInteraction,
                    modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag("chat.topbar.more")
                ) {
                    Box(
                        modifier = Modifier
                            .size(42.dp)
                            .nolaTactilePress(interactionSource = moreInteraction)
                            .nolaGlassSurface(radius = NolaRadius.pill, strong = false),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.Filled.MoreHoriz,
                            contentDescription = stringResource(R.string.common_more),
                            modifier = Modifier.size(19.dp),
                            tint = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
                DropdownMenu(
                    expanded = showActions,
                    onDismissRequest = { showActions = false }
                ) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.chat_search_loaded_title)) },
                        leadingIcon = {
                            Icon(
                                painterResource(R.drawable.nola_search),
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                        },
                        modifier = Modifier.testTag("chat.topbar.search"),
                        onClick = {
                            showActions = false
                            showIMSearch = true
                        }
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.chat_access_title)) },
                        leadingIcon = {
                            Icon(
                                Icons.Outlined.Shield,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                        },
                        modifier = Modifier.testTag("chat.topbar.access"),
                        enabled = presentationReady && !composerDrafts.initializing.value,
                        onClick = {
                            showActions = false
                            showAccess = true
                        }
                    )
                    if (isWebHostModel && state.executionBackends.isNotEmpty()) {
                        HorizontalDivider(
                            modifier = Modifier.padding(vertical = 4.dp),
                            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
                        )
                        state.executionBackends.forEach { backend ->
                            val isSelected = backend.id == state.currentExecutionBackend
                            DropdownMenuItem(
                                text = { Text(backend.displayName) },
                                trailingIcon = if (isSelected) {
                                    { Icon(Icons.Filled.Check, contentDescription = null, modifier = Modifier.size(16.dp)) }
                                } else null,
                                onClick = {
                                    viewModel.selectExecutionBackend(backend.id)
                                    showActions = false
                                }
                            )
                        }
                    }
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = 4.dp),
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
                    )
                    state.conversationId?.let { activeConversationId ->
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.chat_rename_conversation)) },
                            enabled = draftWritable,
                            onClick = {
                                renameTargetId = activeConversationId
                                renameDraft = conversationTitle
                                showActions = false
                            }
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.chat_v2_branch_conversation)) },
                            modifier = Modifier.testTag("chat.v2.branch"),
                            enabled = draftWritable && !state.processingState.blocksInput,
                            onClick = {
                                showActions = false
                                viewModel.branchConversation()
                            }
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.chat_v2_workspace_review)) },
                            modifier = Modifier.testTag("chat.v2.workspace_review"),
                            enabled = presentationReady,
                            onClick = {
                                showActions = false
                                viewModel.openWorkspaceReview()
                            }
                        )
                        HorizontalDivider(
                            modifier = Modifier.padding(vertical = 4.dp),
                            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
                        )
                    }
                    DropdownMenuItem(text = { Text(stringResource(R.string.chat_experts)) },
                        modifier = Modifier.testTag("chat.experts.open"),
                        enabled = draftWritable && !preparingExpertPicker,
                        onClick = { showActions = false; openExpertPicker() })
                    DropdownMenuItem(text = { Text(stringResource(R.string.expert_manage)) },
                        modifier = Modifier.testTag("chat.experts.manage.local"),
                        onClick = { showActions = false; showExpertManagement = true; showExpertPicker = true; viewModel.refreshConversationExperts(restoreSelection = false) })
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = 4.dp),
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
                    )
                    DropdownMenuItem(text = { Text(stringResource(R.string.chat_open_context_settings)) },
                        modifier = Modifier.testTag("chat.context.open"),
                        enabled = presentationReady,
                        onClick = {
                            showActions = false
                            inspector = null
                            showContextSheet = ContextDisplayMode.Context
                            showContextSheetOpen = true
                        })
                    ConversationInspector.entries.forEach { target ->
                        DropdownMenuItem(text = { Text(stringResource(target.label)) }, onClick = {
                            showActions = false
                            if (target == ConversationInspector.Settings && inspector != target) {
                                viewModel.beginParameterEditing()
                            }
                            if (target == ConversationInspector.Resources) showContextSheet = ContextDisplayMode.Context
                            showContextSheetOpen = false
                            inspector = toggleInspector(inspector, target)
                        })
                    }
                }
            }
        }

        // Centered green online status pill below the title when connected to a remote Host
        if (isWebHostModel) {
            val hostName = state.hostDisplayName?.takeIf { it.isNotBlank() }
                ?: stringResource(R.string.models_web_host)
            val statusColor = if (state.hostOnline) com.nola.ui.components.HostOnlineGreen else MaterialTheme.colorScheme.onSurfaceVariant
            val pillBg = if (state.hostOnline) {
                com.nola.ui.components.HostOnlineGreen.copy(alpha = if (NolaColors.isDark) 0.14f else 0.10f)
            } else {
                MaterialTheme.colorScheme.surfaceContainerHigh
            }
            val pillBorder = if (state.hostOnline) {
                com.nola.ui.components.HostOnlineGreen.copy(alpha = if (NolaColors.isDark) 0.35f else 0.30f)
            } else {
                MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 2.dp, bottom = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    onClick = {
                        hostSheetInitialTab = 0
                        showHostWorkspaceSheet = true
                        viewModel.browseHostWorkspaceDirectories(null)
                    },
                    shape = RoundedCornerShape(999.dp),
                    color = pillBg,
                    border = BorderStroke(1.dp, pillBorder),
                    modifier = Modifier.testTag("chat.host.status.pill"),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            painter = painterResource(R.drawable.nola_host),
                            contentDescription = null,
                            tint = statusColor,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = "$hostName · ${stringResource(if (state.hostOnline) R.string.host_status_online else R.string.host_status_offline)}",
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.Medium,
                            color = statusColor,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 220.dp),
                        )
                    }
                }
            }
        }

        if (showHostWorkspaceSheet && isWebHostModel) {
            val hostName = state.hostDisplayName?.takeIf { it.isNotBlank() }
                ?: stringResource(R.string.models_web_host)
            com.nola.ui.components.HostWorkspaceAndModelsSheet(
                hostDisplayName = hostName,
                hostOnline = state.hostOnline,
                initialTab = hostSheetInitialTab,
                currentWorkspaceRoot = state.hostWorkspaceRoot,
                isScratchWorkspace = state.hostWorkspaceIsScratch,
                listing = state.hostWorkspaceListing,
                loading = state.hostWorkspaceLoading,
                switching = state.hostWorkspaceSwitching,
                error = state.hostWorkspaceError,
                hostModels = state.hostModels,
                hostDefaultModelName = state.hostDefaultModelName,
                activeHostModelOverride = state.activeHostModelOverride,
                modelSwitching = state.hostModelSwitching,
                onBrowse = { path -> viewModel.browseHostWorkspaceDirectories(path) },
                onSelectWorkspace = { workspacePath ->
                    viewModel.switchConversationHostWorkspace(workspacePath) {
                        showHostWorkspaceSheet = false
                    }
                },
                onSelectModel = { modelId ->
                    viewModel.switchConversationHostModel(modelId) {
                        showHostWorkspaceSheet = false
                    }
                },
                onDismiss = {
                    showHostWorkspaceSheet = false
                    viewModel.clearHostWorkspaceError()
                },
            )
        }

        if (!presentationReady && state.processingState == ProcessingState.BuildingContext) {
            Box(Modifier.weight(1f).fillMaxWidth().testTag("chat.conversation.loading"), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    CircularProgressIndicator()
                    Text(stringResource(R.string.chat_loading_conversation), color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        } else Box(Modifier.weight(1f).fillMaxWidth()) {
            androidx.compose.runtime.CompositionLocalProvider(
                LocalAndroidAttachmentPreview provides { req ->
                    inspectorPreview = req
                    inspector = ConversationInspector.Resources
                }
            ) {
            transcriptStates.SaveableStateProvider(state.conversationId ?: "new-conversation") {
            ChatTranscript(
            state = state,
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
                val precedingUser = if (idx > 0) {
                    state.messages.subList(0, idx).lastOrNull { it.role == ChatRole.user && it.text.isNotBlank() }
                } else {
                    state.messages.lastOrNull { it.role == ChatRole.user && it.text.isNotBlank() }
                }
                if (precedingUser != null) {
                    viewModel.regenerateFromUserMessage(precedingUser)
                }
            } else null,
            onQuoteMessage = if (state.expertContextOwner == null && state.taskChildOwner == null) { quotedText ->
                if (canMutateDraft()) {
                    val snippet = quotedText.trim().take(240).let { s -> if (quotedText.trim().length > 240) "$s…" else s }
                    val blockquote = snippet.lines().joinToString("\n") { "> $it" } + "\n\n"
                    val merged = if (composerDraft.text.value.isBlank()) blockquote else "$blockquote${composerDraft.text.value}"
                    composerDraft.text.value = merged
                    editor = TextFieldValue(merged, TextRange(merged.length))
                    composerDraft.caret = editor.selection.end
                    focusComposer()
                }
            } else null,
            expertReplies = expertReplies,
            resumableExpertMessages = resumableExpertMessages,
            resumingExpertMessage = resumingExpertMessage,
            onResumeExpertMessage = viewModel::resumeOriginalExpertMessage,
            uiSurfaces = uiSurfaces,
            uiSurfaceFailure = if (hasForeignExpertMessage) stringResource(R.string.canonical_message_owner_error) else uiSurfaceFailure,
            onCancelQueuedUiAction = viewModel::cancelRejectedQueuedUiAction,
            onUiSubmit = viewModel::submitUiInteraction,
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
            onLongPress = { actionMessageId = it.id },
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
            onStopHost = stopRecoveredRun,
            onInspectUnknownEffects = viewModel::inspectUnknownEffects,
            onUnknownEffectDecision = viewModel::resolveUnknownEffects,
            onCompactionSourceRequested = viewModel::locateCompactionSource,
            onCompactionSourceConsumed = viewModel::consumeCompactionSourceTarget,
            onCancelTask = { taskId -> viewModel.cancelAgentTask(viewModel.composerDrafts.ownerKey(state.conversationId), taskId) },
            loadTaskDetail = viewModel::loadTaskChildDetail,
            taskRecovery = if (state.executionHostBinding == null) viewModel::taskRecovery else null,
            onSendTaskGuidance = { taskId, message -> viewModel.sendAgentTaskGuidance(viewModel.composerDrafts.ownerKey(state.conversationId), taskId, message).await() },
            scrollToMessageId = pendingScrollToMessageId,
            onScrollToMessageConsumed = { pendingScrollToMessageId = null },
            scrollToBottomNonce = scrollToBottomNonce,
        )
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
            val permissionStatus = state.permissionApplicationStatus
            if (permissionStatus in setOf("saving", "pending", "failed")) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = NolaSpacing.lg),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    TextButton(
                        onClick = {
                            viewModel.beginParameterEditing()
                            inspector = ConversationInspector.Settings
                        },
                        modifier = Modifier
                            .weight(1f, fill = false)
                            .heightIn(min = 48.dp)
                            .testTag("chat.controls.permission")
                    ) {
                        Column {
                            Text(stringResource(R.string.chat_permission_mode) + ": " + stringResource(
                                when (state.permissionMode) {
                                    com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto -> R.string.permission_mode_workspace_auto
                                    com.nola.core.AndroidAgentPermissionMode.Cautious -> R.string.chat_permission_mode_cautious
                                    com.nola.core.AndroidAgentPermissionMode.AllowAll -> R.string.chat_permission_mode_allow_all
                                }
                            ))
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
                        TextButton(
                            onClick = { viewModel.retrySavePermissionMode() },
                            modifier = Modifier
                                .heightIn(min = 48.dp)
                                .testTag("chat.controls.permission.retry")
                        ) {
                            Text(stringResource(R.string.common_retry))
                        }
                    }
                }
            }
            if (commandsVisible) {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 180.dp)
                        .padding(horizontal = 16.dp, vertical = 4.dp)
                        .clip(RoundedCornerShape(20.dp))
                        .background(MaterialTheme.colorScheme.surface)
                        .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp)),
                    contentPadding = PaddingValues(6.dp)
                ) {
                    items(commandCandidates, key = { it.name }) { command ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 52.dp)
                                .testTag("chat.command.${command.name}")
                                .clip(RoundedCornerShape(10.dp))
                                .background(if (commandCandidates.getOrNull(commandIndex) == command) MaterialTheme.colorScheme.primaryContainer else androidx.compose.ui.graphics.Color.Transparent)
                                .clickable { completeCommand(command) }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            Text("/${command.name}", fontWeight = FontWeight.Medium)
                            Text(
                                stringResource(command.label),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f)
                            )
                        }
                    }
                    if (commandCandidates.isEmpty()) item { Text(stringResource(R.string.composer_command_invalid), Modifier.padding(12.dp)) }
                }
            }
            if (mentionsVisible) {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 180.dp)
                        .padding(horizontal = 16.dp, vertical = 4.dp)
                        .clip(RoundedCornerShape(20.dp))
                        .background(MaterialTheme.colorScheme.surface)
                        .border(1.dp, NolaColors.glassBorder, RoundedCornerShape(20.dp)),
                    state = mentionListState,
                    contentPadding = PaddingValues(6.dp)
                ) {
                    if (mentionCandidates.isEmpty()) item { Text(stringResource(R.string.chat_no_matching_experts), Modifier.padding(12.dp)) }
                    items(mentionCandidates, key = { it.id }) { expert ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 52.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .background(if (mentionCandidates.getOrNull(mentionIndex)?.id == expert.id)
                                    MaterialTheme.colorScheme.primaryContainer else androidx.compose.ui.graphics.Color.Transparent)
                                .clickable { selectMention(expert.id) }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(32.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.surfaceContainer),
                                contentAlignment = Alignment.Center
                            ) {
                                Text(
                                    expert.name.take(1).uppercase(),
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold
                                )
                            }
                            Column(Modifier.weight(1f)) {
                                Text(expert.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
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
            state.expertHostConfirmationStatus?.let { status ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).testTag("chat.expert.host.pending")) {
                    Text(status, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(onClick = viewModel::checkOriginalExpertHostRequest,
                        enabled = !state.checkingExpertHostAdmission,
                        modifier = Modifier.heightIn(min = 48.dp).testTag("chat.expert.host.check-original")) {
                        Text(stringResource(R.string.expert_host_check_original))
                    }
                    if (state.checkingExpertHostAdmission) LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
            if (state.expertContextOwner != null) {
                Text(stringResource(R.string.expert_child_read_only), Modifier.padding(horizontal = 20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                state.expertContextParentId?.let { parent -> TextButton(onClick = { viewModel.loadConversation(parent) }) { Text(stringResource(R.string.chat_task_return_parent)) } }
            } else if (state.taskChildOwner != null) {
                TextButton(onClick = { state.taskChildOwner?.let { viewModel.loadConversation(it.parentConversationId) } }) {
                    Text(stringResource(R.string.chat_task_return_parent))
                }
            } else key(composerDraft) {
                val activeHostModelLabel = state.activeHostModelOverride?.takeIf { it.isNotBlank() }
                    ?: state.hostDefaultModelName?.takeIf { it.isNotBlank() }
                    ?: state.currentModel?.name
                    ?: stringResource(R.string.models_web_host)
                val hostPlaceholder = if (isWebHostModel) {
                    state.hostDisplayName?.takeIf { it.isNotBlank() }?.let { hostName ->
                        stringResource(R.string.chat_ask_host_placeholder, hostName)
                    }
                } else {
                    null
                }
                ChatComposerBar(
                modifier = Modifier
                    .widthIn(max = 760.dp)
                    .align(Alignment.CenterHorizontally),
                placeholderText = hostPlaceholder,
                topToolbar = {
                    val efforts = state.availableReasoningEfforts
                    val savingReasoning by viewModel.savingReasoningPreference.collectAsStateWithLifecycle()
                    var showRuntimeSheet by remember { mutableStateOf(false) }
                    var selectedExternalModelId by remember(state.currentExecutionBackend) { mutableStateOf("") }
                    val activeBackend = remember(state.executionBackends, state.currentExecutionBackend) {
                        state.executionBackends.firstOrNull { it.id == state.currentExecutionBackend }
                    }
                    val isExternalRuntime = state.currentExecutionBackend != "nola"
                    val runtimeAccent = when (state.currentExecutionBackend) {
                        "codex" -> Color(0xFF0D9488)
                        "claude_code" -> Color(0xFFC96442)
                        "antigravity" -> Color(0xFF4F46E5)
                        "opencode" -> Color(0xFF6366F1)
                        else -> MaterialTheme.colorScheme.primary
                    }
                    if (showRuntimeSheet && state.executionBackends.isNotEmpty()) {
                        ModalBottomSheet(
                            onDismissRequest = { showRuntimeSheet = false },
                            containerColor = MaterialTheme.colorScheme.surface,
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 20.dp, vertical = 8.dp)
                                    .navigationBarsPadding(),
                                verticalArrangement = Arrangement.spacedBy(16.dp),
                            ) {
                                Text(
                                    text = activeBackend?.displayName ?: "Nola",
                                    style = MaterialTheme.typography.titleMedium,
                                )
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .horizontalScroll(rememberScrollState()),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    state.executionBackends.forEach { backend ->
                                        val selected = backend.id == state.currentExecutionBackend
                                        val enabled = backend.availabilityState == com.nola.data.remote.dto.ExecutionBackendAvailability.Available
                                        val chipTone = when (backend.id) {
                                            "codex" -> Color(0xFF0D9488)
                                            "claude_code" -> Color(0xFFC96442)
                                            "antigravity" -> Color(0xFF4F46E5)
                                            "opencode" -> Color(0xFF6366F1)
                                            else -> MaterialTheme.colorScheme.primary
                                        }
                                        Surface(
                                            onClick = {
                                                if (enabled) {
                                                    viewModel.selectExecutionBackend(backend.id)
                                                    selectedExternalModelId = ""
                                                }
                                            },
                                            shape = RoundedCornerShape(999.dp),
                                            color = if (selected) chipTone.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                            border = BorderStroke(1.dp, if (selected) chipTone.copy(alpha = 0.45f) else Color.Transparent),
                                        ) {
                                            Row(
                                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            ) {
                                                Box(
                                                    modifier = Modifier
                                                        .size(6.dp)
                                                        .clip(CircleShape)
                                                        .background(if (enabled) chipTone else MaterialTheme.colorScheme.outline.copy(alpha = 0.4f))
                                                )
                                                Text(
                                                    text = backend.displayName,
                                                    style = MaterialTheme.typography.labelLarge,
                                                    color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f),
                                                )
                                                backend.version?.takeIf { it.isNotBlank() && backend.id != "nola" }?.let { ver ->
                                                    Text(
                                                        text = "v$ver",
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                                val backendModels = activeBackend?.models.orEmpty()
                                if (isExternalRuntime && backendModels.isNotEmpty()) {
                                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                        backendModels.take(10).forEach { m ->
                                            val isSelected = selectedExternalModelId == m.id ||
                                                (selectedExternalModelId.isEmpty() && m.id == activeBackend?.defaultModelId)
                                            Surface(
                                                onClick = { selectedExternalModelId = m.id },
                                                shape = RoundedCornerShape(12.dp),
                                                color = if (isSelected) runtimeAccent.copy(alpha = 0.10f)
                                                else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
                                            ) {
                                                Row(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                                    verticalAlignment = Alignment.CenterVertically,
                                                    horizontalArrangement = Arrangement.SpaceBetween,
                                                ) {
                                                    Text(
                                                        text = m.displayName,
                                                        style = MaterialTheme.typography.bodyMedium,
                                                        maxLines = 1,
                                                        overflow = TextOverflow.Ellipsis,
                                                        modifier = Modifier.weight(1f),
                                                    )
                                                    m.contextWindow?.takeIf { it > 0 }?.let { ctx ->
                                                        Text(
                                                            text = "${ctx / 1000}k",
                                                            style = MaterialTheme.typography.labelSmall,
                                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    val modelEfforts = backendModels.firstOrNull {
                                        it.id == selectedExternalModelId || it.id == activeBackend?.defaultModelId
                                    }?.reasoningEfforts ?: backendModels.firstOrNull()?.reasoningEfforts.orEmpty()
                                    if (modelEfforts.isNotEmpty()) {
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .horizontalScroll(rememberScrollState()),
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            modelEfforts.forEach { level ->
                                                val isDefault = level.equals(
                                                    activeBackend?.defaultReasoningEffort,
                                                    ignoreCase = true,
                                                )
                                                Surface(
                                                    shape = RoundedCornerShape(999.dp),
                                                    color = if (isDefault) runtimeAccent.copy(alpha = 0.14f)
                                                    else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                                ) {
                                                    Text(
                                                        text = level,
                                                        style = MaterialTheme.typography.labelMedium,
                                                        color = if (isDefault) runtimeAccent else MaterialTheme.colorScheme.onSurfaceVariant,
                                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                                Spacer(modifier = Modifier.height(8.dp))
                            }
                        }
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (isWebHostModel && state.executionBackends.isNotEmpty()) {
                            val activeModelLabel = if (isExternalRuntime) {
                                activeBackend?.models?.firstOrNull { it.id == selectedExternalModelId }?.displayName
                                    ?: activeBackend?.models?.firstOrNull { it.id == activeBackend.defaultModelId }?.displayName
                                    ?: activeBackend?.defaultModelId
                            } else null
                            val pillLabel = listOfNotNull(
                                activeBackend?.displayName ?: "Nola",
                                activeModelLabel,
                            ).joinToString(" · ")
                            Surface(
                                onClick = { showRuntimeSheet = true },
                                shape = RoundedCornerShape(999.dp),
                                color = if (isExternalRuntime) runtimeAccent.copy(alpha = 0.12f) else NolaColors.glassFill,
                                border = BorderStroke(
                                    1.dp,
                                    if (isExternalRuntime) runtimeAccent.copy(alpha = 0.35f) else NolaColors.glassBorder,
                                ),
                                modifier = Modifier.testTag("chat.composer.runtime.pill"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(6.dp)
                                            .clip(CircleShape)
                                            .background(if (isExternalRuntime) runtimeAccent else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f))
                                    )
                                    Text(
                                        text = pillLabel,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = if (isExternalRuntime) runtimeAccent else MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.widthIn(max = 132.dp),
                                    )
                                    Icon(
                                        imageVector = Icons.Filled.ExpandMore,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }
                        }
                        if (isWebHostModel) {
                            // Workspace pill (vector folder icon, zero raw emoji)
                            val wsFallback = stringResource(
                                if (state.hostWorkspaceIsScratch) R.string.host_workspace_sandbox_badge
                                else R.string.host_workspace_pill_default
                            )
                            val wsLabel = com.nola.ui.components.hostWorkspaceCompactPath(
                                state.hostWorkspaceRoot,
                                wsFallback,
                            )
                            Surface(
                                onClick = {
                                    hostSheetInitialTab = 0
                                    showHostWorkspaceSheet = true
                                    viewModel.browseHostWorkspaceDirectories(null)
                                },
                                shape = RoundedCornerShape(999.dp),
                                color = NolaColors.glassFill,
                                border = BorderStroke(1.dp, NolaColors.glassBorder),
                                modifier = Modifier.testTag("chat.host.workspace.pill"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Icon(
                                        painter = painterResource(R.drawable.nola_folder),
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = wsLabel,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.widthIn(max = 150.dp),
                                    )
                                    Icon(
                                        imageVector = Icons.Filled.ExpandMore,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }

                            // Host model pill with subtle host monitor badge
                            Surface(
                                onClick = {
                                    hostSheetInitialTab = 1
                                    showHostWorkspaceSheet = true
                                },
                                shape = RoundedCornerShape(999.dp),
                                color = NolaColors.glassFill,
                                border = BorderStroke(1.dp, NolaColors.glassBorder),
                                modifier = Modifier.testTag("chat.host.model.pill"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Icon(
                                        painter = painterResource(R.drawable.nola_models),
                                        contentDescription = null,
                                        tint = com.nola.ui.components.HostAccentBlue,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = activeHostModelLabel,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.widthIn(max = 150.dp),
                                    )
                                    Icon(
                                        painter = painterResource(R.drawable.nola_host),
                                        contentDescription = null,
                                        tint = com.nola.ui.components.HostAccentBlue.copy(alpha = 0.85f),
                                        modifier = Modifier.size(12.dp),
                                    )
                                    Icon(
                                        imageVector = Icons.Filled.ExpandMore,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }
                        }

                        Box {
                            Surface(
                                onClick = { showModelMenu = true },
                                shape = RoundedCornerShape(999.dp),
                                color = NolaColors.glassFill,
                                border = BorderStroke(1.dp, NolaColors.glassBorder),
                                modifier = Modifier.testTag("chat.modelPicker"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Icon(
                                        painter = painterResource(R.drawable.nola_models),
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = state.currentModel?.name ?: stringResource(R.string.chat_no_model_configured),
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.widthIn(max = 160.dp),
                                    )
                                    Icon(
                                        imageVector = Icons.Filled.ExpandMore,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }
                        DropdownMenu(
                            expanded = showModelMenu,
                            onDismissRequest = { showModelMenu = false },
                            modifier = Modifier.heightIn(max = 320.dp)
                        ) {
                            Text(stringResource(if (isWebHostModel) R.string.execution_scope_host else R.string.execution_scope_local), modifier = Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall)
                            Text(stringResource(R.string.execution_scope_child), modifier = Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall)
                            val sourceOrder = listOf(
                                ModelInfo.ModelSource.Local,
                                ModelInfo.ModelSource.WebHost,
                                ModelInfo.ModelSource.Cloud
                            )
                            val modelsBySource = state.availableModels
                                .groupBy { it.source }
                                .toSortedMap(compareBy { sourceOrder.indexOf(it).takeIf { index -> index >= 0 } ?: Int.MAX_VALUE })
                            modelsBySource.forEach { (source, models) ->
                                val (icon, label) = when (source) {
                                    ModelInfo.ModelSource.Cloud -> Icons.Filled.Cloud to stringResource(R.string.models_official_models)
                                    ModelInfo.ModelSource.Local -> Icons.Filled.PhoneAndroid to stringResource(R.string.models_local_models)
                                    ModelInfo.ModelSource.WebHost -> Icons.Filled.Computer to stringResource(R.string.models_web_host)
                                }
                                DropdownMenuItem(
                                    text = {
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            Icon(icon, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
                                            Spacer(Modifier.width(8.dp))
                                            Text(label, style = MaterialTheme.typography.labelSmall)
                                        }
                                    },
                                    onClick = { /* section header, no-op */ },
                                    enabled = false
                                )
                                models.forEach { model ->
                                    DropdownMenuItem(
                                        text = {
                                            Row(verticalAlignment = Alignment.CenterVertically) {
                                                Column(Modifier.weight(1f)) {
                                                    Text(model.name, style = MaterialTheme.typography.bodyMedium)
                                                    Text(
                                                        when (model.source) {
                                                            ModelInfo.ModelSource.Local -> stringResource(R.string.chat_execution_device)
                                                            ModelInfo.ModelSource.Cloud -> stringResource(R.string.chat_execution_cloud)
                                                            ModelInfo.ModelSource.WebHost -> if (
                                                                state.hybridDeviceToolsEnabled && state.hybridDeviceCapabilities.isNotEmpty()
                                                            ) stringResource(R.string.chat_execution_hybrid)
                                                            else stringResource(R.string.chat_execution_host)
                                                        },
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = MaterialTheme.colorScheme.onSurfaceVariant
                                                    )
                                                }
                                                if (
                                                    model.selectionId == state.currentModel?.selectionId &&
                                                    model.source == state.currentModel?.source
                                                ) {
                                                    Icon(
                                                        Icons.Filled.Check, null, Modifier.size(16.dp),
                                                        tint = MaterialTheme.colorScheme.primary
                                                    )
                                                }
                                            }
                                        },
                                        onClick = {
                                            viewModel.setModel(model)
                                            showModelMenu = false
                                        }
                                    )
                                }
                                if (source != modelsBySource.keys.last()) {
                                    HorizontalDivider()
                                }
                            }
                            if (state.availableModels.isNotEmpty()) {
                                HorizontalDivider()
                            }
                            DropdownMenuItem(
                                modifier = Modifier.testTag("chat.modelPicker.manageHost"),
                                text = { Text(stringResource(R.string.models_web_host)) },
                                onClick = { showModelMenu = false; onOpenHost() }
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.chat_add_model_cta), style = MaterialTheme.typography.bodyMedium) },
                                leadingIcon = {
                                    Icon(
                                        Icons.Filled.Add,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.primary
                                    )
                                },
                                onClick = {
                                    showModelMenu = false
                                    onOpenModels()
                                }
                            )
                        }
                        }
                        ReasoningEffortMenu(
                            efforts,
                            state.currentParameters.reasoningPreference ?: state.currentParameters.reasoningTier ?: "automatic",
                            enabled = !savingReasoning && !state.processingState.blocksInput,
                            onSelect = viewModel::selectReasoningPreference,
                        )
                        var showPermissionModeMenu by remember { mutableStateOf(false) }
                        Box {
                            val permLabel = stringResource(
                                when (state.permissionMode) {
                                    com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto -> R.string.permission_mode_workspace_auto
                                    com.nola.core.AndroidAgentPermissionMode.Cautious -> R.string.chat_permission_mode_cautious
                                    com.nola.core.AndroidAgentPermissionMode.AllowAll -> R.string.chat_permission_mode_allow_all
                                }
                            )
                            Surface(
                                onClick = { showPermissionModeMenu = true },
                                enabled = !state.permissionSaving,
                                shape = RoundedCornerShape(999.dp),
                                color = NolaColors.glassFill,
                                border = BorderStroke(
                                    1.dp,
                                    if (state.permissionSaveFailed) MaterialTheme.colorScheme.error.copy(alpha = 0.6f)
                                    else NolaColors.glassBorder
                                ),
                                modifier = Modifier
                                    .heightIn(min = 44.dp)
                                    .testTag("chat.composer.permissionMode"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Filled.Security,
                                        contentDescription = null,
                                        tint = if (state.permissionSaveFailed) MaterialTheme.colorScheme.error
                                        else MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = permLabel,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    Icon(
                                        imageVector = Icons.Filled.ExpandMore,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }
                            DropdownMenu(
                                expanded = showPermissionModeMenu,
                                onDismissRequest = { showPermissionModeMenu = false },
                            ) {
                                Text(
                                    stringResource(R.string.chat_permission_mode),
                                    modifier = Modifier.padding(12.dp),
                                    style = MaterialTheme.typography.labelMedium,
                                )
                                com.nola.core.AndroidAgentPermissionMode.entries.forEach { mode ->
                                    val labelRes = when (mode) {
                                        com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto -> R.string.permission_mode_workspace_auto
                                        com.nola.core.AndroidAgentPermissionMode.Cautious -> R.string.chat_permission_mode_cautious
                                        com.nola.core.AndroidAgentPermissionMode.AllowAll -> R.string.chat_permission_mode_allow_all
                                    }
                                    DropdownMenuItem(
                                        text = { Text(stringResource(labelRes)) },
                                        trailingIcon = {
                                            if (state.permissionMode == mode) {
                                                Icon(Icons.Filled.Check, contentDescription = null)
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
                        if (state.hostGoalInProgress) {
                            Surface(
                                onClick = { inspector = ConversationInspector.Progress },
                                shape = RoundedCornerShape(999.dp),
                                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f),
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.35f)),
                                modifier = Modifier
                                    .heightIn(min = 44.dp)
                                    .testTag("chat.composer.goalProgress"),
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Icon(
                                        painter = painterResource(R.drawable.nola_goal),
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = stringResource(R.string.inspector_progress),
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                                        maxLines = 1,
                                    )
                                }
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
                        val updated = editExpertText(editorValue, next, inlineMentions)
                        if (editorValue.text != next.text) {
                            undoMention = if (updated.mentions != inlineMentions) MentionEdit(editorValue, inlineMentions) to updated else null
                            mentionDismissed = null; commandDismissed = null; commandError = null
                        }
                        applyEdit(updated)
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
                                commandCandidates.getOrNull(commandIndex)?.let(::completeCommand)
                            }
                            true
                        }
                        Key.Tab -> { commandCandidates.getOrNull(commandIndex)?.let(::completeCommand); true }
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
                enabled = !preparingExpertPicker && !state.processingState.blocksInput && !state.executionTeardownPending && !state.permissionSaving && !composerDrafts.initializing.value,
                showGoalProgress = state.hostGoalInProgress,
                isGenerating = stopRecoveredRun != null || (presentationReady && state.processingState.isGenerating && ComposerCommand.parse(inputText)?.first == null),
                onAttach = {
                    if (canMutateDraft() && !isImportingAttachments) {
                        composerDrafts.beginPicker(state.conversationId)
                        attachmentPicker.launch(
                            arrayOf(
                                "image/*",
                                "text/*",
                                "application/json",
                                "application/xml",
                                "application/pdf",
                                "application/rtf",
                                "application/msword",
                                "application/vnd.ms-excel",
                                "application/vnd.ms-powerpoint",
                                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                                "application/vnd.oasis.opendocument.text",
                                "application/vnd.oasis.opendocument.spreadsheet"
                            )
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
                    } else false
                },
                onRemoveAttachment = { id -> if (canMutateDraft()) attachments = attachments.filterNot { it.id == id } },
                onSendOrStop = sendOrStop@ {
                    if (stopRecoveredRun != null) {
                        stopRecoveredRun()
                        return@sendOrStop
                    }
                    val isValidSlashCommand = ComposerCommand.parse(inputText)?.first != null
                    val canStopGeneration = presentationReady && state.processingState.isGenerating && !isValidSlashCommand
                    if (canStopGeneration) {
                        if (!hasCurrentDraftScope()) return@sendOrStop
                        viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
                        return@sendOrStop
                    }
                    if (!hasCurrentDraftScope()) return@sendOrStop
                    // Stopping an exact active owner must remain available even
                    // when a separate draft cannot currently be persisted.
                    if ((!state.processingState.isGenerating || isValidSlashCommand) && !canMutateDraft()) return@sendOrStop
                    Log.d("NolaAgentProtocol", "ui_send_tapped processing=${state.processingState} " +
                            "permission_saving=${state.permissionSaving} permission_failed=${state.permissionSaveFailed} importing=$isImportingAttachments")
                    if (executeCommand()) { /* Local command consumed before any admission. */ }
                    else if (state.processingState.isGenerating) {
                        viewModel.cancelGeneration(viewModel.composerDrafts.ownerKey(state.conversationId), state.activeResponseId)
                    } else if (attachments.isEmpty() && mentionOnly(inputText, inlineMentions)) {
                        attachmentMessage = context.getString(R.string.expert_mention_needs_text)
                    } else if (state.currentModel == null) {
                        showModelMenu = true
                    } else if (!state.processingState.blocksInput && !state.permissionSaving) {
                        val trimmed = if (inlineMentions.isEmpty()) inputText.trim() else inputText
                        if (!isImportingAttachments && (trimmed.isNotBlank() || attachments.isNotEmpty())) {
                            scrollToBottomNonce += 1
                            viewModel.sendMessage(
                                composeAttachmentPrompt(trimmed, attachments),
                                expertParticipantAgentIds = selectedExpertIds, inlineMentions = inlineMentions,
                                messageMeta = attachmentMessageMeta(trimmed, attachments),
                                attachments = attachments.mapNotNull { attachment ->
                                    attachment.base64Data?.let { data ->
                                        com.nola.domain.model.ModelAttachment(
                                            name = attachment.name,
                                            mimeType = attachment.mimeType,
                                            base64Data = data,
                                        )
                                    }
                                },
                            )
                            // The owner store clears input only after submission
                            // CAS succeeds. A conflict must preserve this draft.
                        }
                    }
                }
            ) }
        }
    }

    }
    }

    actionMessage?.let { message ->
        val displayText = visibleMessageDisplayText(message)
        ChatMessageActionSheet(
            message = message,
            displayText = displayText,
            onDismiss = { actionMessageId = null },
            onCopy = {
                val clipboard = context.getSystemService(android.content.Context.CLIPBOARD_SERVICE)
                    as android.content.ClipboardManager
                clipboard.setPrimaryClip(
                    android.content.ClipData.newPlainText(
                        context.getString(R.string.chat_message_actions_title),
                        displayText
                    )
                )
                actionMessageId = null
            },
            onSaveLearning = if (message.role == ChatRole.assistant && !state.processingState.isGenerating) {
                { statement, appliesToFuture ->
                    val appContext = context.applicationContext
                    scope.launch(kotlinx.coroutines.Dispatchers.IO) {
                        try {
                            recordLearningFeedback(PersonalIntelligenceCore.from(appContext), message, statement, appliesToFuture)
                        } catch (cancelled: kotlinx.coroutines.CancellationException) {
                            throw cancelled
                        } catch (e: Exception) {
                            val detail = e.localizedMessage?.takeIf { it.isNotBlank() } ?: e.javaClass.simpleName
                            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Main) {
                                android.widget.Toast.makeText(
                                    appContext,
                                    appContext.getString(R.string.chat_save_failed_detail, detail),
                                    android.widget.Toast.LENGTH_LONG,
                                ).show()
                            }
                        }
                    }
                    if (appliesToFuture) {
                        intelligenceViewModel.saveEntry(
                            kind = IntelligenceEntryKind.Preference,
                            index = null,
                            value = statement
                        )
                    }
                    actionMessageId = null
                }
            } else {
                null
            }
        )
    }

    v2EditTarget?.let { target ->
        var submitting by remember(target.id) { mutableStateOf(false) }
        NolaAlertDialog(
            modifier = Modifier.imePadding().dismissImeOnBlankTap(),
            onDismissRequest = { if (!submitting) v2EditTargetId = null },
            title = { Text(stringResource(R.string.chat_edit_resend)) },
            text = {
                OutlinedTextField(
                    value = v2EditDraft,
                    onValueChange = { v2EditDraft = it },
                    enabled = !submitting,
                    supportingText = state.error?.let { message -> { Text(message) } },
                    minLines = 2,
                    maxLines = 8,
                    modifier = Modifier.fillMaxWidth().testTag("chat.v2.edit.input")
                )
            },
            confirmButton = {
                TextButton(
                    enabled = !submitting && v2EditDraft.isNotBlank() && !state.processingState.blocksInput,
                    onClick = {
                        if (!submitting) {
                            submitting = true
                            scope.launch {
                                try {
                                    if (viewModel.truncateAndResendV2Message(target, v2EditDraft)) v2EditTargetId = null
                                } finally {
                                    submitting = false
                                }
                            }
                        }
                    },
                ) { Text(stringResource(R.string.chat_edit_resend)) }
            },
            dismissButton = {
                TextButton(enabled = !submitting, onClick = { v2EditTargetId = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }

    state.v2WorkspaceReview?.let { reviewState ->
        V2WorkspaceReviewSheet(
            review = reviewState,
            onRefresh = viewModel::openWorkspaceReview,
            onDismiss = viewModel::dismissWorkspaceReview,
        )
    }
}


@Composable
internal fun ChatTranscript(
    state: ChatUiState,
    expertReplies: Map<String, List<ChatViewModel.ConversationExpertReply>> = emptyMap(),
    resumableExpertMessages: Set<String> = emptySet(),
    resumingExpertMessage: String? = null,
    onResumeExpertMessage: (String) -> Unit = {},
    uiSurfaces: List<com.nola.data.local.UiSnapshot> = emptyList(),
    uiSurfaceFailure: String? = null,
    onUiSubmit: (suspend (com.nola.data.local.UiSubmission) -> com.nola.ui.generative.UiSubmissionOutcome)? = null,
    onCancelQueuedUiAction: () -> Unit = {},
    onUiAccepted: (com.nola.data.local.UiInteractionReceipt) -> Unit = {},
    onUiRestore: suspend (com.nola.data.local.UiSurfaceIdentity) -> com.nola.data.local.UiSubmission? = { null },
    onUiPreview: (suspend (com.nola.data.local.UiPreviewInput) -> com.nola.data.local.UiPreview)? = null,
    onUiReadHistory: suspend (com.nola.data.local.UiSurfaceRevisionRef) -> com.nola.data.local.UiSnapshot? = { null },
    modifier: Modifier = Modifier,
    listState: androidx.compose.foundation.lazy.LazyListState = rememberLazyListState(),
    onSuggestion: (String) -> Unit = {},
    onOpenModels: () -> Unit = {},
    onLongPress: (ConversationMessage) -> Unit = {},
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
    onInspectUnknownEffects: () -> Unit = {},
    onUnknownEffectDecision: (UnknownEffectRecoveryPresentation, com.nola.data.local.UnknownEffectRecoveryDecision?) -> Unit = { _, _ -> },
    onCompactionSourceRequested: (CompactionSourceNavigator.Request) -> Unit = {},
    onCompactionSourceConsumed: (Long) -> Unit = {},
    onCancelTask: (String) -> Unit = {},
    loadTaskDetail: (suspend (AgentCoreTaskHandle, String, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)? = null,
    taskRecovery: (suspend (AgentCoreTaskHandle, String, com.nola.data.local.UnknownEffectRecoveryDecision?, Boolean) -> Pair<UnknownEffectRecoveryPresentation?, Boolean>)? = null,
    onSendTaskGuidance: suspend (String, String) -> Boolean = { _, _ -> false },
    onResendEditedMessage: ((ConversationMessage) -> Unit)? = null,
    onRegenerateAssistantMessage: ((ConversationMessage) -> Unit)? = null,
    onQuoteMessage: ((String) -> Unit)? = null,
    onExpertMention: ((InlineExpertMention) -> Unit)? = null,
    scrollToMessageId: String? = null,
    onScrollToMessageConsumed: () -> Unit = {},
    scrollToBottomNonce: Int = 0,
) {
    val uiEntryUnavailable = stringResource(R.string.chat_ui_entry_unavailable)
    val effectiveOnUiSubmit: suspend (com.nola.data.local.UiSubmission) -> com.nola.ui.generative.UiSubmissionOutcome =
        onUiSubmit ?: { com.nola.ui.generative.UiSubmissionOutcome.Rejected(uiEntryUnavailable) }
    val timelineMessages = state.timelineMessages()
    val currentTimelineIds = remember(timelineMessages) { timelineMessages.map { it.id } }
    val expertFollowSignal = remember(expertReplies) {
        expertReplies.values.flatten().map { reply ->
            Triple(reply.submissionId, (reply.text.length + expertThinkingLength(reply)) / 24, reply.isStreaming)
        }
    }
    var knownTimelineIds by remember(state.conversationId) { mutableStateOf<List<String>?>(null) }
    val appendedMessageIds = ChatTimelineMotionPolicy.appendedMessageIds(knownTimelineIds, currentTimelineIds)
    LaunchedEffect(currentTimelineIds) {
        if (knownTimelineIds != currentTimelineIds) knownTimelineIds = currentTimelineIds
    }
    // orderedRuns/orderedTasks materialize their full projection. Build the
    // owner index once per authoritative projection so each visible message
    // does an O(1) lookup while answer text is streaming.
    val skillRunsByOwnerTurn = remember(state.coreSkillProjection) {
        state.coreSkillProjection.orderedRuns.groupBy { it.ownerParentTurnId }
    }
    val taskHandlesById = remember(state.coreTaskProjection) {
        state.coreTaskProjection.orderedTasks.associateBy { it.id }
    }
    var followsLatest by rememberSaveable(state.conversationId) { mutableStateOf(true) }
    var reviewingPermission by remember(listState) { mutableStateOf(false) }
    var userScrollSession by remember(listState) { mutableStateOf(false) }
    val reduceMotion = rememberReduceMotionEnabled()
    val currentReduceMotion by rememberUpdatedState(reduceMotion)
    val permissionNavigation = state.pendingPermissionNavigation(
        messageCount = timelineMessages.size,
        hasUiSurfaceFailure = uiSurfaceFailure != null,
        dockedV2SurfaceCount = 0,
    )
    val currentPermissionNavigation by rememberUpdatedState(permissionNavigation)
    val permissionScope = rememberCoroutineScope()

    val followRequests = remember(listState, state.conversationId) {
        kotlinx.coroutines.channels.Channel<Unit>(kotlinx.coroutines.channels.Channel.CONFLATED)
    }
    suspend fun scrollToLatestContent(animated: Boolean) {
        val lastIndex = listState.layoutInfo.totalItemsCount - 1
        if (lastIndex < 0) return
        if (animated) {
            listState.animateScrollToItem(lastIndex)
        } else {
            listState.scrollToItem(lastIndex)
        }
    }

    val transcriptHeaderCount =
        (if (state.compactionSourceStatus != CompactionSourceStatus.Idle) 1 else 0) +
        (if (state.rejectedQueuedUiAction?.takeIf { it.identity.conversationId == state.conversationId } != null) 1 else 0) +
        (if (uiSurfaceFailure != null) 1 else 0)

    LaunchedEffect(scrollToBottomNonce) {
        if (scrollToBottomNonce > 0) {
            followsLatest = true
            userScrollSession = false
            reviewingPermission = false
            followRequests.trySend(Unit)
            scrollToLatestContent(animated = !currentReduceMotion)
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
            val targetIndex = transcriptHeaderCount + msgIndex
            if (currentReduceMotion) listState.scrollToItem(targetIndex) else listState.animateScrollToItem(targetIndex)
        }
        onScrollToMessageConsumed()
    }
    LaunchedEffect(listState.interactionSource) {
        listState.interactionSource.interactions.collect { interaction ->
            if (interaction is androidx.compose.foundation.interaction.DragInteraction.Start) {
                userScrollSession = true
                followsLatest = false
                reviewingPermission = false
            }
        }
    }

    val readerScroll = remember(listState, state.conversationId) {
        object : androidx.compose.ui.input.nestedscroll.NestedScrollConnection {
            private var towardLatest = false
            override fun onPreScroll(available: androidx.compose.ui.geometry.Offset,
                                     source: androidx.compose.ui.input.nestedscroll.NestedScrollSource): androidx.compose.ui.geometry.Offset {
                if (source == androidx.compose.ui.input.nestedscroll.NestedScrollSource.UserInput && available.y != 0f) {
                    userScrollSession = true
                    reviewingPermission = false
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
                if (userScrollSession && towardLatest && !listState.canScrollForward && !reviewingPermission) followsLatest = true
                userScrollSession = false
                if (followsLatest) followRequests.trySend(Unit)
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
        val targetIndex = transcriptHeaderCount + index
        if (reduceMotion) listState.scrollToItem(targetIndex) else listState.animateScrollToItem(targetIndex)
        onCompactionSourceConsumed(state.compactionSourceRequest)
    }

    LaunchedEffect(listState, timelineMessages.size, followRequests, state.compactionSourceStatus) {
        snapshotFlow {
            val layout = listState.layoutInfo
            Triple(layout.viewportSize.height, layout.totalItemsCount,
                layout.visibleItemsInfo.map { it.index to it.size })
        }.collect {
            if (followsLatest && !userScrollSession && state.compactionSourceStatus != CompactionSourceStatus.Loading) {
                followRequests.trySend(Unit)
            }
        }
    }

    // One frame consumer survives a burst of deltas. Cancelling a delay-based
    // effect on every 24 characters starved follow until the stream paused.
    LaunchedEffect(followRequests) {
        for (request in followRequests) {
            fun windowMillis() = if (currentReduceMotion) NolaMotion.reducedMotionFollowPasses * NolaMotion.reducedMotionFollowInterval
                else NolaMotion.followPasses * NolaMotion.followInterval
            var deadline = android.os.SystemClock.uptimeMillis() + windowMillis()
            do {
                androidx.compose.runtime.withFrameNanos { }
                if (!followsLatest || userScrollSession) break
                if (followRequests.tryReceive().isSuccess) deadline = android.os.SystemClock.uptimeMillis() + windowMillis()
                if (listState.canScrollForward && !listState.isScrollInProgress) {
                    // Input may cancel an individual scroll, not the persistent
                    // request consumer that must resume after the gesture.
                    try {
                        scrollToLatestContent(animated = false)
                    } catch (cancelled: kotlinx.coroutines.CancellationException) {
                        if (!kotlinx.coroutines.currentCoroutineContext()[kotlinx.coroutines.Job]?.isActive.let { it == true }) {
                            throw cancelled
                        }
                    }
                }
            } while (android.os.SystemClock.uptimeMillis() < deadline)
        }
    }

    // Network/agent completion and visual presentation completion are separate
    // lifecycle boundaries. Follow late Markdown/tool layout for a bounded
    // window after visible content changes. An always-running timer kept waking
    // every 90 ms even for an idle conversation.
    LaunchedEffect(
        followRequests,
        followsLatest,
        userScrollSession,
        timelineMessages.size,
        timelineMessages.lastOrNull()?.id,
        (timelineMessages.lastOrNull()?.text?.length ?: 0) / 24,
        state.thinking.length / 24,
        expertFollowSignal,
        state.toolEvents.size,
        state.toolEvents.lastOrNull()?.id,
        state.toolEvents.lastOrNull()?.status,
        ((state.toolEvents.lastOrNull()?.resultSummary?.length ?: 0) +
            (state.toolEvents.lastOrNull()?.detailPreview?.length ?: 0)) / 24,
        state.processingState.isGenerating,
        state.v2CompactionSummary,
        state.userQuestionQueue.firstOrNull()?.requestId,
        state.hostPermissionQueue.firstOrNull()?.id,
        state.agentPermissionRequest?.requestId,
        state.unknownEffectRecovery?.snapshotId,
        state.error,
    ) {
        followRequests.trySend(Unit)
    }

    Column(modifier = modifier.fillMaxSize()) {
        Box(Modifier.weight(1f).fillMaxWidth()) {
        LazyColumn(
            modifier = Modifier.fillMaxSize().nestedScroll(readerScroll).testTag("chat-transcript-list").semantics {
                this[ChatTranscriptMessageIds] = currentTimelineIds
            },
            state = listState,
            contentPadding = PaddingValues(top = 10.dp, bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            if (timelineMessages.isEmpty() && !state.processingState.isGenerating) {
                item {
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
                        onPrimaryAction = onOpenModels
                    )
                }
            }

            if (state.compactionSourceStatus != CompactionSourceStatus.Idle) {
                item(key = "compaction-source-status") {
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

            state.rejectedQueuedUiAction?.takeIf { it.identity.conversationId == state.conversationId }?.let { receipt ->
                item(key = "rejected-ui-action-${receipt.identity.submissionId}") {
                    Column(Modifier.padding(16.dp).testTag("chat.uiAction.rejected")) {
                        Text(stringResource(R.string.chat_ui_action_not_executed))
                        TextButton(onClick = onCancelQueuedUiAction, enabled = !state.cancellingQueuedUiAction,
                            modifier = Modifier.testTag("chat.uiAction.cancel")) {
                            Text(stringResource(R.string.chat_ui_action_remove))
                        }
                    }
                }
            }
            uiSurfaceFailure?.let { message -> item(key = "ui-surface-error") {
                Text(message, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
            } }
            items(timelineMessages, key = { ChatTimelineMotionPolicy.itemKey(state.conversationId, it.id) }) { message ->
                val isActiveResponse = message.id == state.activeResponseId
                val shouldAnimateEntrance = remember(message.id) {
                    state.processingState.isGenerating && message.id in appendedMessageIds
                }
                var entrancePlayed by remember(message.id) { mutableStateOf(false) }
                val entranceAlpha = remember(message.id) {
                    Animatable(if (shouldAnimateEntrance && !reduceMotion) 0f else 1f)
                }
                val entranceOffset = remember(message.id) {
                    Animatable(if (shouldAnimateEntrance && !reduceMotion) 8f else 0f)
                }
                LaunchedEffect(message.id, reduceMotion) {
                    if (reduceMotion) {
                        entranceAlpha.snapTo(1f)
                        entranceOffset.snapTo(0f)
                        entrancePlayed = true
                    } else if (shouldAnimateEntrance && !entrancePlayed) {
                        entrancePlayed = true
                        kotlinx.coroutines.coroutineScope {
                            launch {
                                entranceAlpha.animateTo(1f, tween(NolaMotion.messageEntrance, easing = NolaMotion.streamRevealEasing))
                            }
                            launch {
                                entranceOffset.animateTo(0f, tween(NolaMotion.messageEntrance, easing = NolaMotion.streamRevealEasing))
                            }
                        }
                    }
                }
                val ownerTurnId = if (isActiveResponse) {
                    state.activeTurnId
                } else {
                    message.meta?.get(AGENT_CORE_TURN_ID_META_KEY)
                }
                Box(
                    modifier = Modifier.fillMaxWidth().graphicsLayer {
                        alpha = entranceAlpha.value
                        translationY = entranceOffset.value.dp.toPx()
                    },
                    contentAlignment = Alignment.TopCenter
                ) {
                    Column(Modifier.widthIn(max = 860.dp)) {
                    val historicalThinking = remember(message.id, message.meta) {
                        if (isActiveResponse) "" else decodeAgentThinkingFromMeta(message.meta)
                    }
                    MessageBubble(
                        message = message,
                        isConversationGenerating = state.processingState.blocksInput || state.executionTeardownPending,
                        modifier = Modifier.widthIn(max = 860.dp),
                        isActiveResponse = isActiveResponse,
                        revealOnFirstComposition = isActiveResponse || message.id == state.revealResponseId,
                        isStreaming = isActiveResponse && state.processingState.isGenerating,
                        isRetryingModel = isActiveResponse && state.traceProjection.phase == "model_retry",
                        isCompactingContext = isActiveResponse && state.traceProjection.phase == "compacting",
                        thinking = if (isActiveResponse) {
                            state.thinking
                        } else {
                            historicalThinking
                        },
                        thinkingFinished = if (isActiveResponse) {
                            state.thinkingFinished
                        } else {
                            historicalThinking.isNotEmpty()
                        },
                        thinkingEnabled = state.currentParameters.enableThinking,
                        liveToolEvents = if (isActiveResponse) {
                            state.toolEvents.lastOrNull { event ->
                                event.status in setOf(
                                    "queued",
                                    "running",
                                    "waiting",
                                    "permission_required",
                                    "suspended",
                                    "retry_waiting",
                                )
                            }?.let(::listOf).orEmpty()
                        } else {
                            emptyList()
                        },
                        liveAnswerSources = if (isActiveResponse) state.answerSources else emptyList(),
                        skillRuns = ownerTurnId?.let(skillRunsByOwnerTurn::get).orEmpty(),
                        taskHandles = canonicalTaskHandles(state.coreTaskProjection.sessionId, message.canonicalParts, taskHandlesById),
                        taskGuidance = state.coreTaskProjection.guidance,
                        conversationId = state.conversationId,
                        onCancelTask = onCancelTask,
                        loadTaskDetail = loadTaskDetail,
                        taskRecovery = taskRecovery,
                        onSendTaskGuidance = onSendTaskGuidance,
                        onCompactionSourceRequested = onCompactionSourceRequested,
                        onLongPress = { onLongPress(message) },
                        onResendEditedMessage = onResendEditedMessage,
                        onRegenerate = if (message.role == com.nola.domain.model.ChatRole.assistant &&
                            !isActiveResponse && !state.processingState.blocksInput &&
                            message.id == timelineMessages.lastOrNull { it.role == com.nola.domain.model.ChatRole.assistant }?.id &&
                            onRegenerateAssistantMessage != null
                        ) { { onRegenerateAssistantMessage(message) } } else null,
                        onQuote = onQuoteMessage,
                        onExpertMention = onExpertMention,
                        uiPartContent = { part -> CanonicalUiReference(part, uiSurfaces, onUiReadHistory, effectiveOnUiSubmit, onUiAccepted, onUiRestore, onUiPreview) },
                    )
                    if (message.role == com.nola.domain.model.ChatRole.user) {
                        expertReplies[message.id].orEmpty().forEach { reply ->
                            ConversationExpertReplyBubble(reply, Modifier.padding(top = 6.dp), onResolveHostPermission,
                                onAllowAlwaysHostPermission,
                                onResolveLocalPermission, onHostPermissionInstruction, onLocalPermissionInstruction,
                                uiPartContent = { part -> CanonicalUiReference(part, uiSurfaces, onUiReadHistory, effectiveOnUiSubmit, onUiAccepted, onUiRestore, onUiPreview) })
                        }
                        if (message.id in resumableExpertMessages) TextButton(onClick = { onResumeExpertMessage(message.id) },
                            enabled = resumingExpertMessage == null) { Text(stringResource(R.string.chat_resume_expert_message)) }
                    }

                    }
                }
            }

            state.v2CompactionSummary?.takeIf { it.isNotBlank() }?.let { summary ->
                item(key = "v2_compaction_summary") {
                    V2CompactionSummaryBanner(
                        summary = summary,
                        onDismiss = onDismissV2CompactionSummary,
                    )
                }
            }

            val questionQueue = state.userQuestionQueue
            questionQueue.firstOrNull()?.let { prompt ->
                item(key = "v2_user_question_${prompt.requestId}") {
                    V2UserQuestionCard(
                        prompt = prompt,
                        isSubmitting = state.submittingUserQuestionId == prompt.requestId,
                        pendingCount = questionQueue.size,
                        onRespond = onRespondV2UserQuestion,
                    )
                }
            }

            state.hostPermissionQueue.firstOrNull()?.let { request ->
                val taskAttribution = request.taskId?.let { taskId ->
                    state.coreTaskProjection.tasks[taskId]?.lineage?.title?.takeIf { it.isNotBlank() } ?: taskId
                }
                item(key = "host_permission_${request.id}") {
                    HostPermissionCard(
                        request = request,
                        onDecision = onResolveHostPermission,
                        onInstruction = onHostPermissionInstruction,
                        onAllowAlways = onAllowAlwaysHostPermission,
                        taskAttribution = taskAttribution,
                        pendingCount = state.hostPermissionQueue.size,
                    )
                }
            }
            state.agentPermissionRequest?.takeIf { state.agentPermissionAction == null }?.let { request ->
                item(key = "local_agent_permission_${request.requestId}") {
                    LocalPermissionCard(request, onResolveLocalPermission, onLocalPermissionInstruction)
                }
            }

            state.unknownEffectRecovery?.takeIf { it.conversationId == state.conversationId }?.let { snapshot ->
                item(key = "unknown-effects-${snapshot.snapshotId}") {
                    UnknownEffectRecoveryCard(snapshot, state.resolvingUnknownEffects, onUnknownEffectDecision)
                }
            }
            state.error?.let { error ->
                item(key = "error") {
                    ChatErrorInlineRow(
                        message = error,
                        onRetry = onEditAndRetry ?: onRefreshHost,
                        onDismiss = onDismissError,
                    )
                }
            }

            // Place the bottom tail anchor after all messages, V2 cards, permission cards,
            // and error recovery cards so scrollToLatestContent brings bottom action buttons
            // fully into view without leaving canScrollForward stuck true.
            item(key = "chat-transcript-tail") {
                Spacer(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(12.dp)
                        .testTag(CHAT_TRANSCRIPT_TAIL_TEST_TAG)
                )
            }
        }
        val canScrollToBottom by remember(listState) {
            derivedStateOf { listState.canScrollForward }
        }
        androidx.compose.animation.AnimatedVisibility(
            visible = !followsLatest && canScrollToBottom && timelineMessages.isNotEmpty(),
            modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp),
            enter = fadeIn(com.nola.ui.components.nolaTween(NolaMotion.base, reduceMotion)) +
                androidx.compose.animation.slideInVertically(
                    animationSpec = com.nola.ui.components.nolaTween(NolaMotion.base, reduceMotion),
                    initialOffsetY = { it / 3 },
                ),
            exit = fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast, reduceMotion)) +
                androidx.compose.animation.slideOutVertically(
                    animationSpec = com.nola.ui.components.nolaTween(NolaMotion.fast, reduceMotion),
                    targetOffsetY = { it / 3 },
                ),
        ) {
            val fabHaptics = rememberNolaHaptics()
            Surface(
                shape = CircleShape,
                color = MaterialTheme.colorScheme.surface,
                shadowElevation = 6.dp,
                tonalElevation = 2.dp,
                border = androidx.compose.foundation.BorderStroke(
                    0.5.dp,
                    MaterialTheme.colorScheme.outline.copy(alpha = 0.22f)
                ),
                modifier = Modifier.size(48.dp),
            ) {
                IconButton(
                    onClick = {
                        fabHaptics.selection()
                        reviewingPermission = false
                        followsLatest = true
                        userScrollSession = false
                        permissionScope.launch {
                            try { scrollToLatestContent(animated = !currentReduceMotion) }
                            finally { followRequests.trySend(Unit) }
                        }
                    },
                    modifier = Modifier.fillMaxSize().testTag("chat.transcript.followLatest"),
                ) {
                    Icon(
                        Icons.Filled.ArrowDownward,
                        contentDescription = stringResource(R.string.room_latest),
                        modifier = Modifier.size(18.dp),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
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

@Composable
internal fun ChatErrorInlineRow(
    message: String,
    onRetry: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Rounded.ErrorOutline,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.error,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (onRetry != null) {
            Box(
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(onClick = onRetry)
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(R.string.common_retry),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                )
            }
        }
        IconButton(
            onClick = onDismiss,
            modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Close,
                contentDescription = stringResource(R.string.chat_error_dismiss),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(16.dp),
            )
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

private const val MAX_CHAT_ATTACHMENTS = 10

internal fun attachmentUrisFromClip(clip: ClipData?): List<Uri> = buildList {
    if (clip == null) return@buildList
    for (index in 0 until clip.itemCount) {
        clip.getItemAt(index).uri?.let(::add)
    }
}.distinct()

private fun composeAttachmentPrompt(text: String, attachments: List<AndroidChatAttachment>): String {
    if (attachments.isEmpty()) return text
    val documentAttachments = attachments.filterNot { it.mimeType.startsWith("image/") }
    if (documentAttachments.isEmpty()) return text
    val attachmentBlock = documentAttachments.joinToString("\n\n") { attachment ->
        """
        <attachment name="${escapeAttachmentAttribute(attachment.name)}" type="${escapeAttachmentAttribute(attachment.typeLabel)}" size="${attachment.sizeLabel}">
        ${attachment.content}
        </attachment>
        """.trimIndent()
    }
    return buildString {
        if (text.isNotBlank()) appendLine(text)
        appendLine()
        appendLine("[User Attachments]")
        append(attachmentBlock)
    }
}

private const val MESSAGE_ATTACHMENTS_META_KEY = "nola.attachments"
private const val MESSAGE_DISPLAY_TEXT_META_KEY = "nola.displayMessage"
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
    attachments.forEach { attachment ->
        append(escapeAttachmentPayloadField(attachment.name))
        append('\t')
        append(escapeAttachmentPayloadField(attachment.typeLabel))
        append('\t')
        append(attachment.sizeBytes)
        append('\t')
        append(escapeAttachmentPayloadField(attachment.uri))
        append('\t')
        append(escapeAttachmentPayloadField(attachment.mimeType))
        append('\n')
    }
}

private fun escapeAttachmentPayloadField(value: String): String = buildString(value.length) {
    value.forEach { character ->
        when (character) {
            '\\' -> append("\\\\")
            '\t' -> append("\\t")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            else -> append(character)
        }
    }
}

private fun unescapeAttachmentPayloadField(value: String): String = buildString(value.length) {
    var index = 0
    while (index < value.length) {
        val character = value[index]
        if (character != '\\' || index == value.lastIndex) {
            append(character)
            index += 1
            continue
        }
        index += 1
        when (value[index]) {
            '\\' -> append('\\')
            't' -> append('\t')
            'n' -> append('\n')
            'r' -> append('\r')
            else -> {
                append('\\')
                append(value[index])
            }
        }
        index += 1
    }
}

internal data class MessageAttachment(
    val name: String,
    val type: String,
    val sizeBytes: Int,
    val uri: String,
    val mimeType: String
) {
    val sizeLabel: String
        get() = when {
            sizeBytes < 1024 -> "$sizeBytes B"
            sizeBytes < 1024 * 1024 -> "%.1f KB".format(sizeBytes / 1024.0)
            else -> "%.1f MB".format(sizeBytes / (1024.0 * 1024.0))
        }
}

internal fun decodeMessageAttachments(meta: Map<String, String>?): List<MessageAttachment> {
    val raw = meta?.get(MESSAGE_ATTACHMENTS_META_KEY).orEmpty()
    if (raw.isBlank()) return emptyList()
    if (raw.startsWith(MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX)) {
        return raw
            .removePrefix(MESSAGE_ATTACHMENTS_PAYLOAD_PREFIX)
            .lineSequence()
            .filter { it.isNotEmpty() }
            .mapNotNull { line ->
                val fields = line.split('\t')
                if (fields.size != 5) return@mapNotNull null
                val name = unescapeAttachmentPayloadField(fields[0])
                val type = unescapeAttachmentPayloadField(fields[1])
                val size = fields[2].toIntOrNull() ?: return@mapNotNull null
                val uri = unescapeAttachmentPayloadField(fields[3])
                val mimeType = unescapeAttachmentPayloadField(fields[4])
                if (name.isBlank() || uri.isBlank()) return@mapNotNull null
                MessageAttachment(
                    name = name,
                    type = type,
                    sizeBytes = size,
                    uri = uri,
                    mimeType = mimeType.ifBlank { "*/*" }
                )
            }
            .toList()
    }
    return emptyList()
}

private fun escapeAttachmentAttribute(value: String): String =
    value
        .replace("&", "&amp;")
        .replace("\"", "&quot;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")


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
    onPasteAttachments: (ClipData?) -> Boolean,
    onRemoveAttachment: (String) -> Unit,
    onSendOrStop: () -> Unit,
    showGoalProgress: Boolean = false,
    onFocusChange: (Boolean) -> Unit = {},
    onMentionKey: (Key) -> Boolean = { false },
    editorFocus: FocusRequester = remember { FocusRequester() },
    controlledEditor: TextFieldValue? = null,
    inlineMentions: List<InlineExpertMention> = emptyList(),
    onEditorChange: ((TextFieldValue) -> Unit)? = null,
    undoMention: () -> Boolean = { false },
    topToolbar: (@Composable () -> Unit)? = null,
    placeholderText: String? = null,
) {
    val haptics = rememberNolaHaptics()
    var inputFocused by remember { mutableStateOf(false) }
    var editorValue by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(inputText)) }
    // Keep IME composition local; programmatic mention selection updates only the text/caret.
    val currentEditor = controlledEditor ?: if (editorValue.text == inputText) editorValue else
        androidx.compose.ui.text.input.TextFieldValue(inputText, androidx.compose.ui.text.TextRange(inputText.length))
    val attachmentContentReceiver = remember(onPasteAttachments) {
        object : ReceiveContentListener {
            override fun onReceive(transferableContent: TransferableContent): TransferableContent? {
                return if (onPasteAttachments(transferableContent.clipEntry.clipData)) {
                    null
                } else {
                    transferableContent
                }
            }
        }
    }
    val composerReduceMotion = rememberReduceMotionEnabled()
    val composerBorder by animateColorAsState(
        targetValue = if (inputFocused) NolaColors.composerBorderFocused else NolaColors.composerBorderUnfocused,
        animationSpec = tween(
            durationMillis = if (composerReduceMotion) 0 else NolaMotion.controlState,
            easing = NolaMotion.disclosureEasing,
        ),
        label = "chat-composer-border",
    )
    val canSend = inputText.trim().isNotEmpty() || attachments.isNotEmpty()
    val hasValidSlashCommand = ComposerCommand.parse(inputText)?.first != null
    val canKeyboardSend = !isGenerating && draftWritable &&
        (hasValidSlashCommand || (enabled && !isImportingAttachments && canSend))
    Column(
        modifier = modifier
            .testTag("chat.composer")
            .semantics { chatComposerGenerationActive = isGenerating }
            .fillMaxWidth()
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        topToolbar?.invoke()
        val composerShape = RoundedCornerShape(24.dp)
        Column(
            Modifier
                .fillMaxWidth()
                .clip(composerShape)
                .background(NolaColors.glassStrongFill, composerShape)
                .border(1.dp, composerBorder, composerShape)
                .padding(horizontal = 8.dp, vertical = 6.dp)
        ) {
            if (attachments.isNotEmpty() || !attachmentMessage.isNullOrBlank()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 4.dp, vertical = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (attachments.isNotEmpty()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            attachments.forEach { attachment ->
                                AttachmentChip(
                                    attachment = attachment,
                                    enabled = draftWritable,
                                    onRemove = { onRemoveAttachment(attachment.id) }
                                )
                            }
                        }
                    }
                    if (!attachmentMessage.isNullOrBlank()) {
                        Text(
                            attachmentMessage,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (isImportingAttachments) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                            modifier = Modifier.padding(horizontal = 4.dp)
                        )
                    }
                }
                HorizontalDivider(
                    modifier = Modifier.padding(horizontal = 4.dp, vertical = 6.dp),
                    thickness = 0.5.dp,
                    color = NolaColors.hairlineBorder,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                val attachEnabled = enabled && !isImportingAttachments
                ComposerCircleButton(
                    enabled = attachEnabled,
                    background = if (attachEnabled) MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f) else Color.Transparent,
                    contentColor = if (attachEnabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.45f),
                    onClick = onAttach
                ) {
                    if (isImportingAttachments) {
                        CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(painterResource(R.drawable.nola_plus), contentDescription = stringResource(R.string.chat_attach), modifier = Modifier.size(20.dp))
                    }
                }

                BasicTextField(
                    value = currentEditor,
                    onValueChange = { value -> if (draftWritable) {
                        if (onEditorChange != null) onEditorChange(value) else { editorValue = value; onInputChange(value.text) }
                    } },
                    visualTransformation = expertMentionStyle(inlineMentions),
                    modifier = Modifier
                        .weight(1f)
                        .focusRequester(editorFocus)
                        .testTag("chat.composer.input")
                        .onFocusChanged { inputFocused = it.isFocused; onFocusChange(it.isFocused) }
                        .heightIn(min = 48.dp, max = 180.dp)
                        .contentReceiver(attachmentContentReceiver)
                        .onPreviewKeyEvent { event ->
                            if (event.type == KeyEventType.KeyDown && event.key == Key.Z && (event.isCtrlPressed || event.isMetaPressed) && !event.isShiftPressed && currentEditor.composition == null && undoMention()) true
                            else if (event.type == KeyEventType.KeyDown && event.key in setOf(Key.DirectionLeft, Key.DirectionRight) &&
                                !event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed && !event.isShiftPressed &&
                                currentEditor.selection.collapsed && currentEditor.composition == null && onEditorChange != null &&
                                inlineMentions.any { if (event.key == Key.DirectionLeft) it.end == currentEditor.selection.start else it.start == currentEditor.selection.start }) {
                                val ref = inlineMentions.first { if (event.key == Key.DirectionLeft) it.end == currentEditor.selection.start else it.start == currentEditor.selection.start }
                                onEditorChange(currentEditor.copy(selection = TextRange(if (event.key == Key.DirectionLeft) ref.start else ref.end))); true
                            } else if (event.type == KeyEventType.KeyDown && !event.isCtrlPressed && !event.isMetaPressed && !event.isShiftPressed && !event.isAltPressed && currentEditor.composition == null && onMentionKey(event.key)) true
                            else if (event.type == KeyEventType.KeyDown &&
                                (event.key == Key.Enter || event.key == Key.NumPadEnter) &&
                                !event.isShiftPressed &&
                                !event.isAltPressed &&
                                currentEditor.composition == null &&
                                event.nativeKeyEvent.repeatCount == 0
                            ) {
                                if (canKeyboardSend) {
                                    haptics.primaryAction()
                                    onSendOrStop()
                                    true
                                } else {
                                    false
                                }
                            } else event.type == KeyEventType.KeyDown &&
                                event.key == Key.V &&
                                (event.isCtrlPressed || event.isMetaPressed) &&
                                !event.isAltPressed && !event.isShiftPressed &&
                                currentEditor.composition == null &&
                                event.nativeKeyEvent.repeatCount == 0 &&
                                onPasteAttachments(null)
                        },
                    enabled = draftWritable,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(
                        color = MaterialTheme.colorScheme.onSurface
                    ),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    maxLines = 6,
                    decorationBox = { innerTextField ->
                        Box(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 12.dp),
                            contentAlignment = Alignment.CenterStart
                        ) {
                            if (inputText.isEmpty()) {
                                Text(
                                    placeholderText ?: stringResource(R.string.chat_ask_placeholder),
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.85f),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                            innerTextField()
                        }
                    }
                )

                val sendEnabled = isGenerating || (draftWritable && (hasValidSlashCommand || (enabled && !isImportingAttachments && canSend)))
                val sendBackground = when {
                    isGenerating -> MaterialTheme.colorScheme.error
                    sendEnabled -> MaterialTheme.colorScheme.primary
                    else -> NolaColors.composerDisabledFill
                }
                val sendContent = when {
                    isGenerating -> MaterialTheme.colorScheme.onError
                    sendEnabled -> MaterialTheme.colorScheme.onPrimary
                    else -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.82f)
                }
                ComposerCircleButton(
                    enabled = sendEnabled,
                    background = sendBackground,
                    contentColor = sendContent,
                    onClick = {
                        if (isGenerating) haptics.warning() else haptics.primaryAction()
                        onSendOrStop()
                    }
                ) {
                    val iconState = if (isGenerating) 1 else 2
                    Box(modifier = Modifier.testTag("chat.composer.send")) {
                        AnimatedContent(
                            targetState = iconState,
                            transitionSpec = {
                                fadeIn(com.nola.ui.components.nolaTween(NolaMotion.fast, composerReduceMotion)) togetherWith
                                    fadeOut(com.nola.ui.components.nolaTween(NolaMotion.fast, composerReduceMotion))
                            },
                            label = "chat-composer-action-icon",
                        ) { target ->
                            Icon(
                                painterResource(if (target == 1) R.drawable.nola_stop else R.drawable.nola_arrow),
                                contentDescription = stringResource(if (target == 1) R.string.chat_stop else R.string.chat_send),
                                modifier = Modifier.size(19.dp)
                            )
                        }
                    }
                }
            }
            modelControl()
        }
    }
}

@Composable
private fun AttachmentChip(
    attachment: AndroidChatAttachment,
    enabled: Boolean,
    onRemove: () -> Unit
) {
    val shape = RoundedCornerShape(999.dp)
    Row(
        modifier = Modifier
            .widthIn(max = 260.dp)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f))
            .border(0.5.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f), shape)
            .padding(start = 12.dp, top = 5.dp, end = 4.dp, bottom = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(
            Icons.Filled.Description,
            contentDescription = null,
            modifier = Modifier.size(18.dp),
            tint = MaterialTheme.colorScheme.primary
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                attachment.name,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            Text(
                "${attachment.typeLabel} · ${attachment.sizeLabel}",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
        Box(
            modifier = Modifier
                .size(48.dp)
                .clip(CircleShape)
                .clickable(enabled = enabled, role = Role.Button, onClick = onRemove),
            contentAlignment = Alignment.Center
        ) {
            Icon(
                Icons.Filled.Close,
                contentDescription = stringResource(R.string.chat_attachment_remove),
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@Composable
private fun ComposerCircleButton(
    enabled: Boolean,
    background: Color,
    contentColor: Color,
    onClick: () -> Unit,
    content: @Composable () -> Unit
) {
    val reduceMotion = rememberReduceMotionEnabled()
    val animatedBackground by animateColorAsState(
        targetValue = background,
        animationSpec = tween(
            durationMillis = if (reduceMotion) 0 else NolaMotion.controlState,
            easing = NolaMotion.disclosureEasing,
        ),
        label = "chat-composer-control-background",
    )
    val animatedContentColor by animateColorAsState(
        targetValue = contentColor,
        animationSpec = tween(
            durationMillis = if (reduceMotion) 0 else NolaMotion.controlState,
            easing = NolaMotion.disclosureEasing,
        ),
        label = "chat-composer-control-content",
    )
    val interactionSource = remember { MutableInteractionSource() }
    Box(
        modifier = Modifier
            .size(48.dp)
            .clip(CircleShape)
            .clickable(
                enabled = enabled,
                interactionSource = interactionSource,
                indication = null,
                role = Role.Button,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center
    ) {
        Box(
            modifier = Modifier
                .size(38.dp)
                .nolaTactilePress(interactionSource = interactionSource)
                .clip(CircleShape)
                .background(animatedBackground),
            contentAlignment = Alignment.Center
        ) {
            androidx.compose.runtime.CompositionLocalProvider(
                androidx.compose.material3.LocalContentColor provides animatedContentColor
            ) {
                content()
            }
        }
    }
}

@Composable
fun ChatEmptyState(
    hasModels: Boolean,
    currentModel: ModelInfo?,
    hybridEnabled: Boolean,
    suggestions: List<Pair<String, String>>,
    onSuggestion: (String) -> Unit,
    onPrimaryAction: () -> Unit
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 32.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = 600.dp)
                .fillMaxWidth(),
            horizontalAlignment = Alignment.Start
        ) {
            Text(
                text = stringResource(R.string.chat_empty_title),
                style = MaterialTheme.typography.headlineSmall.copy(
                    fontSize = 30.sp,
                    lineHeight = 36.sp,
                    letterSpacing = (-0.6).sp,
                ),
                fontWeight = FontWeight.Bold,
                color = MaterialTheme.colorScheme.onSurface,
                textAlign = TextAlign.Start
            )
            val guidance = when {
                !hasModels -> R.string.chat_empty_no_models
                currentModel == null -> R.string.chat_empty_has_models
                currentModel.source == ModelInfo.ModelSource.WebHost ->
                    if (hybridEnabled) R.string.chat_empty_mode_hybrid else R.string.chat_empty_mode_host
                currentModel.source == ModelInfo.ModelSource.Local -> R.string.chat_empty_mode_device
                else -> R.string.chat_empty_mode_cloud
            }
            Spacer(Modifier.height(8.dp))
            Text(
                text = stringResource(guidance),
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontSize = 14.5.sp,
                    lineHeight = 22.sp,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Start,
            )
            if (hasModels) {
                Spacer(Modifier.height(24.dp))
                val suggestionIcons = listOf(
                    Icons.Filled.Build,
                    Icons.Filled.Description,
                    Icons.Filled.AutoAwesome,
                )
                BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                    val useThreeColumns = maxWidth >= 520.dp
                    val visibleSuggestions = suggestions.take(3)
                    if (useThreeColumns) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            visibleSuggestions.forEachIndexed { idx, (title, prompt) ->
                                val icon = suggestionIcons[idx % suggestionIcons.size]
                                Surface(
                                    onClick = { onSuggestion(prompt) },
                                    shape = RoundedCornerShape(18.dp),
                                    color = MaterialTheme.colorScheme.surface,
                                    border = BorderStroke(1.dp, NolaColors.glassBorder),
                                    modifier = Modifier
                                        .weight(1f)
                                        .heightIn(min = 112.dp),
                                ) {
                                    Column(
                                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                                        verticalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.SpaceBetween,
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Surface(
                                                shape = RoundedCornerShape(8.dp),
                                                color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.055f),
                                                border = BorderStroke(0.75.dp, NolaColors.hairlineBorder),
                                                modifier = Modifier.size(30.dp),
                                            ) {
                                                Box(contentAlignment = Alignment.Center) {
                                                    Icon(
                                                        imageVector = icon,
                                                        contentDescription = null,
                                                        modifier = Modifier.size(15.dp),
                                                        tint = MaterialTheme.colorScheme.onSurface,
                                                    )
                                                }
                                            }
                                            Icon(
                                                imageVector = Icons.Filled.NorthEast,
                                                contentDescription = null,
                                                modifier = Modifier.size(13.dp),
                                                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.65f),
                                            )
                                        }
                                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                            Text(
                                                title,
                                                style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp),
                                                fontWeight = FontWeight.SemiBold,
                                                color = MaterialTheme.colorScheme.onSurface,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            Text(
                                                prompt,
                                                style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 17.sp),
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            visibleSuggestions.forEachIndexed { idx, (title, prompt) ->
                                val icon = suggestionIcons[idx % suggestionIcons.size]
                                Surface(
                                    onClick = { onSuggestion(prompt) },
                                    shape = RoundedCornerShape(18.dp),
                                    color = MaterialTheme.colorScheme.surface,
                                    border = BorderStroke(1.dp, NolaColors.glassBorder),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = 60.dp),
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Surface(
                                            shape = RoundedCornerShape(8.dp),
                                            color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.055f),
                                            border = BorderStroke(0.75.dp, NolaColors.hairlineBorder),
                                            modifier = Modifier.size(30.dp),
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Icon(
                                                    imageVector = icon,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(15.dp),
                                                    tint = MaterialTheme.colorScheme.onSurface,
                                                )
                                            }
                                        }
                                        Column(
                                            modifier = Modifier.weight(1f),
                                            verticalArrangement = Arrangement.spacedBy(2.dp),
                                        ) {
                                            Text(
                                                title,
                                                style = MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp),
                                                fontWeight = FontWeight.SemiBold,
                                                color = MaterialTheme.colorScheme.onSurface,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            Text(
                                                prompt,
                                                style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.5.sp, lineHeight = 18.sp),
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                        Icon(
                                            imageVector = Icons.Filled.NorthEast,
                                            contentDescription = null,
                                            modifier = Modifier.size(14.dp),
                                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.65f),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                Spacer(Modifier.height(20.dp))
                Row(
                    modifier = Modifier
                        .clip(CircleShape)
                        .background(NolaDialogTokens.primaryCtaContainerColor)
                        .border(1.dp, NolaDialogTokens.primaryCtaBorderColor, CircleShape)
                        .clickable(role = Role.Button, onClick = onPrimaryAction)
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 24.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        stringResource(R.string.chat_add_model_cta),
                        style = MaterialTheme.typography.labelLarge,
                        color = NolaDialogTokens.primaryCtaContentColor
                    )
                }
            }
        }
    }
}

private fun expertThinkingLength(reply: ChatViewModel.ConversationExpertReply): Int = maxOf(reply.thinking.length,
    reply.message?.canonicalParts?.filterIsInstance<ConversationProjectionV1.Part.Reasoning>()?.sumOf { it.summary?.length ?: 0 } ?: 0)

@Composable
internal fun ConversationExpertReplyBubble(reply: ChatViewModel.ConversationExpertReply, modifier: Modifier = Modifier,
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
    val color = rememberExpertBubbleColor(reply.participant.agentId)
    val dark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val tint = color.background(dark)
    val narrow = LocalConfiguration.current.screenWidthDp < 360
    val bubblePadding = if (narrow) 12.dp else 14.dp
    val compactWidth = expertReplyBubbleWidth(reply.text, bubblePadding)
    Row(modifier.fillMaxWidth().padding(horizontal = nolaPageGutter())
        .testTag("expert.reply.${reply.submissionId}")
        .semantics { expertReplyStreaming = reply.isStreaming; expertReplyThinkingLength = expertThinkingLength(reply) },
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(if (narrow) 8.dp else 10.dp)) {
        ExpertReplyIdentity(reply.participant.displayName)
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
                    thinking = reply.thinking, thinkingFinished = reply.thinkingFinished, liveToolEvents = reply.toolEvents, uiPartContent = uiPartContent)
                if (!reply.isStreaming && reply.state !in setOf("completed", "completed_with_warnings")) Text(label,
                    style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else if (reply.text.isNotBlank()) {
                StreamingText(reply.text, isStreaming = reply.isStreaming, modifier = bubble)
                MessageCopyAction(reply.text)
            } else Text(label, modifier = bubble, style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurface)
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
) {
    val canAllowAlways = !request.deviceBridge && request.allowConversation && onAllowAlways != null
    val prefix = request.suggestedPrefix?.trim()?.takeIf { it.isNotEmpty() }
    val alwaysAllowLabel = if (canAllowAlways) {
        if (prefix != null) stringResource(R.string.permission_allow_always_prefix, prefix)
        else stringResource(R.string.permission_allow_always)
    } else null
    PermissionDialog(toolName = request.toolName,
        message = listOf(request.safeReviewText.orEmpty(), request.message, if (request.permissionInstructions.isEmpty()) "" else
            stringResource(R.string.permission_guidance_recorded) + "\n" + request.permissionInstructions.joinToString("\n") { it.instruction }
        ).filter { it.isNotBlank() }.joinToString("\n\n"),
        reason = request.message.takeIf { it.isNotBlank() },
        commandPreview = listOf(
            request.safeReviewText.orEmpty(),
            if (request.permissionInstructions.isEmpty()) "" else
                stringResource(R.string.permission_guidance_recorded) + "\n" + request.permissionInstructions.joinToString("\n") { it.instruction },
        ).filter { it.isNotBlank() }.joinToString("\n\n").takeIf { it.isNotBlank() },
        executionLocation = if (request.deviceBridge) stringResource(R.string.permission_location_device)
            else stringResource(R.string.permission_location_host, stringResource(R.string.permission_connected_host)),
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
        taskAttribution = taskAttribution, pendingCount = pendingCount,
        onProvideInstruction = if (request.supportsIntervention && !request.deviceBridge && request.nonce != null) ({ instruction -> onInstruction(request.id, instruction) }) else null)
}

@Composable
private fun V2CompactionSummaryBanner(
    summary: String,
    onDismiss: () -> Unit,
) {
    Card(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.xs)
            .testTag("chat.v2.compactionBanner"),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f)),
        shape = RoundedCornerShape(NolaRadius.md),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Filled.Info,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = summary,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            IconButton(
                onClick = onDismiss,
                modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.Filled.Close,
                    contentDescription = stringResource(R.string.common_close),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun V2UserQuestionCard(
    prompt: V2UserQuestionPrompt,
    isSubmitting: Boolean = false,
    pendingCount: Int = 1,
    onRespond: (String, String?) -> Unit,
) {
    var answerText by rememberSaveable(prompt.requestId) { mutableStateOf("") }
    var selectedOption by rememberSaveable(prompt.requestId) { mutableStateOf<String?>(null) }
    LaunchedEffect(isSubmitting) {
        if (!isSubmitting) selectedOption = null
    }
    Card(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = NolaSpacing.lg, vertical = NolaSpacing.sm)
            .testTag("chat.v2.userQuestionCard"),
        colors = CardDefaults.cardColors(containerColor = NolaDialogTokens.containerColor),
        border = androidx.compose.foundation.BorderStroke(1.dp, NolaDialogTokens.borderColor),
        shape = NolaDialogTokens.shape,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Filled.QuestionAnswer,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = prompt.question,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                if (pendingCount > 1) {
                    Surface(
                        shape = RoundedCornerShape(50),
                        color = MaterialTheme.colorScheme.primaryContainer,
                        modifier = Modifier.testTag("chat.v2.userQuestionCountBadge"),
                    ) {
                        Text(
                            text = "1/$pendingCount",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            if (prompt.options.isNotEmpty()) {
                val optionRowShape = NolaDialogTokens.optionShape
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    prompt.options.forEach { option ->
                        val isSelected = selectedOption == option || answerText == option
                        val optionInteraction = remember { MutableInteractionSource() }
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .nolaTactilePress(
                                    interactionSource = optionInteraction,
                                    pressedScale = NolaMotion.tactileRowScale,
                                )
                                .clip(optionRowShape)
                                .background(
                                    if (isSelected) NolaDialogTokens.optionSelectedContainerColor
                                    else NolaDialogTokens.optionContainerColor,
                                    optionRowShape,
                                )
                                .border(
                                    1.dp,
                                    if (isSelected) NolaColors.composerBorderFocused else NolaDialogTokens.optionBorderColor,
                                    optionRowShape,
                                )
                                .clickable(
                                    enabled = !isSubmitting,
                                    interactionSource = optionInteraction,
                                    indication = null,
                                    role = Role.Button,
                                ) {
                                    if (!isSubmitting) {
                                        selectedOption = option
                                        onRespond(prompt.requestId, option)
                                    }
                                }
                                .heightIn(min = 48.dp)
                                .padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = option,
                                style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.5.sp),
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                color = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                            if (isSubmitting && selectedOption == option) {
                                Spacer(Modifier.width(8.dp))
                                CircularProgressIndicator(
                                    modifier = Modifier.size(16.dp),
                                    strokeWidth = 2.dp,
                                )
                            }
                        }
                    }
                }
            }
            androidx.compose.material3.OutlinedTextField(
                value = answerText,
                onValueChange = { answerText = it },
                enabled = !isSubmitting,
                modifier = Modifier.fillMaxWidth(),
                placeholder = { Text(stringResource(R.string.chat_v2_question_placeholder)) },
                singleLine = false,
                maxLines = 4,
            )
            val submitInteraction = remember { MutableInteractionSource() }
            val submitEnabled = !isSubmitting && answerText.isNotBlank()
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                androidx.compose.material3.TextButton(
                    enabled = !isSubmitting,
                    modifier = Modifier.heightIn(min = 44.dp),
                    onClick = {
                        if (!isSubmitting) {
                            onRespond(prompt.requestId, null)
                        }
                    },
                ) {
                    Text(stringResource(R.string.chat_v2_question_skip))
                }
                androidx.compose.material3.Button(
                    enabled = submitEnabled,
                    interactionSource = submitInteraction,
                    shape = NolaDialogTokens.buttonShape,
                    colors = nolaPrimaryButtonColors(),
                    border = nolaPrimaryButtonBorder(enabled = submitEnabled),
                    elevation = nolaFlatButtonElevation(),
                    modifier = Modifier
                        .nolaTactilePress(
                            interactionSource = submitInteraction,
                            pressedScale = NolaMotion.tactileControlScale,
                        )
                        .heightIn(min = 46.dp),
                    onClick = {
                        if (!isSubmitting) {
                            onRespond(prompt.requestId, answerText.trim())
                        }
                    },
                ) {
                    if (isSubmitting) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = NolaDialogTokens.primaryCtaContentColor,
                        )
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(stringResource(R.string.chat_v2_question_submit))
                }
            }
        }
    }
}

@Composable
private fun LocalPermissionCard(request: com.nola.core.AndroidAgentPermissionRequest,
    onDecision: (String, Boolean, Boolean) -> Unit, onInstruction: (String, String) -> Unit) {
    val packageUrl = remember(request.toolName, request.scope) {
        if (request.toolName == "device_github_skill_install") {
            request.scope?.let { scope -> runCatching { JSONObject(scope).optString("url") }.getOrNull() }
                ?.takeIf { it.startsWith("https://github.com/") }
        } else null
    }
    val message = if (packageUrl != null) stringResource(R.string.chat_permission_install_github_skill, packageUrl)
        else request.rationale.ifBlank { request.scope.orEmpty() }
    PermissionDialog(toolName = request.toolName,
        message = listOf(message, if (request.permissionInstructions.isEmpty()) "" else
            stringResource(R.string.permission_guidance_recorded) + "\n" + request.permissionInstructions.joinToString("\n") { it.instruction }
        ).filter { it.isNotBlank() }.joinToString("\n\n"),
        reason = if (packageUrl != null) message else request.rationale.takeIf { it.isNotBlank() },
        commandPreview = listOf(
            if (packageUrl != null) "" else request.scope.orEmpty(),
            if (request.permissionInstructions.isEmpty()) "" else
                stringResource(R.string.permission_guidance_recorded) + "\n" + request.permissionInstructions.joinToString("\n") { it.instruction },
        ).filter { it.isNotBlank() }.joinToString("\n\n").takeIf { it.isNotBlank() },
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
    isRetryingModel: Boolean = false,
    isCompactingContext: Boolean = false,
    thinking: String = "",
    thinkingFinished: Boolean = false,
    thinkingEnabled: Boolean = true,
    liveToolEvents: List<HostAgentToolEvent> = emptyList(),
    liveAnswerSources: List<AnswerSource> = emptyList(),
    skillRuns: List<AgentCoreSkillRun> = emptyList(),
    taskHandles: List<AgentCoreTaskHandle> = emptyList(),
    taskGuidance: Map<String, AgentCoreTaskGuidanceQueue> = emptyMap(),
    conversationId: String? = null,
    onCancelTask: (String) -> Unit = {},
    loadTaskDetail: (suspend (AgentCoreTaskHandle, String, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)? = null,
    taskRecovery: (suspend (AgentCoreTaskHandle, String, com.nola.data.local.UnknownEffectRecoveryDecision?, Boolean) -> Pair<UnknownEffectRecoveryPresentation?, Boolean>)? = null,
    onSendTaskGuidance: suspend (String, String) -> Boolean = { _, _ -> false },
    onCompactionSourceRequested: (CompactionSourceNavigator.Request) -> Unit = {},
    onLongPress: (() -> Unit)? = null,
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
) {
    var activityChoices by remember(message.conversationId, message.id) { mutableStateOf(CanonicalActivityDisclosureChoices()) }
    val isUser = message.role == ChatRole.user
    val alignment = if (isUser) Alignment.End else Alignment.Start
    val surfaceIsLive = message.meta?.get(CONVERSATION_SURFACE_LIVE_META_KEY) == "true"
    val surfaceCurrentToolCallId = message.meta
        ?.get(CONVERSATION_SURFACE_CURRENT_TOOL_CALL_META_KEY)
        .orEmpty()
    val archivedHostToolEvents = remember(message.role, message.meta) {
        if (isUser) emptyList() else decodeHostToolEventsFromMeta(message.meta)
    }
    val hostToolEvents = when {
        isUser -> emptyList()
        isActiveResponse -> liveToolEvents
        surfaceIsLive && surfaceCurrentToolCallId.isNotEmpty() ->
            archivedHostToolEvents
                .filter { it.id == surfaceCurrentToolCallId }
        else -> archivedHostToolEvents
    }
    val skillToolEventIds = skillRuns.mapTo(mutableSetOf()) { "core-skill:${it.runId}" }
    val visibleHostToolEvents = hostToolEvents.filterNot { it.id in skillToolEventIds }
    val hasCanonicalActivities = message.canonicalParts.any {
        it is ConversationProjectionV1.Part.Tool || it is ConversationProjectionV1.Part.Reasoning
    }
    val hasCanonicalSources = message.canonicalParts.any {
        it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation || it is ConversationProjectionV1.Part.Attachment
    }
    val attachments = remember(message.role, message.meta) {
        if (isUser) decodeMessageAttachments(message.meta) else emptyList()
    }
    val archivedAnswerSources = remember(message.role, message.meta) {
        if (isUser) emptyList() else decodeAnswerSourcesFromMeta(message.meta)
    }
    val answerSources = when {
        isUser -> emptyList()
        isActiveResponse -> liveAnswerSources
        else -> archivedAnswerSources
    }
    val visibleText = message.meta?.get(MESSAGE_DISPLAY_TEXT_META_KEY) ?: message.text
    val expertPadding = if (LocalConfiguration.current.screenWidthDp < 360) 12.dp else 14.dp
    val compactExpertWidth = if (assistantContainerColor != null && thinking.isBlank() &&
        !isRetryingModel && !isCompactingContext && visibleHostToolEvents.isEmpty() &&
        skillRuns.isEmpty() && taskHandles.isEmpty() && answerSources.isEmpty() &&
        message.canonicalParts.all { it is ConversationProjectionV1.Part.Text }) {
        expertReplyBubbleWidth(visibleText, expertPadding)
    } else null
    val hapticFeedback = LocalHapticFeedback.current
    val latestLongPress by rememberUpdatedState(onLongPress)
    val messageLongPress = remember(hapticFeedback) {
        {
            hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
            latestLongPress?.invoke()
            Unit
        }
    }
    val context = LocalContext.current

    CanonicalPartReaderBoundary(message.conversationId, message.id, message.canonicalParts) { onReadText ->
    Row(Modifier.fillMaxWidth().padding(contentPadding), horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.Top) {
    Column(
        modifier = modifier
            .weight(1f)
            .testTag(CHAT_MESSAGE_TEST_TAG_PREFIX + message.id)
            .then(if (readOnlyHistory || onLongPress == null) Modifier else Modifier
                .pointerInput(message.id) {
                    awaitEachGesture {
                        val down = awaitFirstDown()
                        val held = awaitLongPressOrCancellation(down.id) ?: return@awaitEachGesture
                        held.consume()
                        messageLongPress()
                        waitForUpOrCancellation()?.consume()
                    }
                }
                .semantics { onLongClick { messageLongPress(); true } }),
        horizontalAlignment = alignment
    ) {
        val replyAttribution = if (!isUser) message.replyAttribution?.takeUnless { it.isNola } else null
        if (readOnlyHistory && historyAuthor != null) {
            Text(historyAuthor, Modifier.testTag("chat.history.author.${message.id}").padding(bottom = 4.dp),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        } else if (!isUser && replyAttribution != null) {
            ReplyAttributionHeader(
                attribution = replyAttribution,
                modifier = Modifier.padding(bottom = 6.dp),
            )
        } else if (!isUser && assistantContainerColor == null) {
            Row(Modifier.padding(bottom = 6.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val markSize = with(LocalDensity.current) { 12.sp.toDp() } + 10.dp
                Box(
                    modifier = Modifier
                        .size(markSize)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                        .border(0.75.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.45f), CircleShape),
                    contentAlignment = Alignment.Center
                ) {
                    Text(
                        "n",
                        fontSize = 12.sp,
                        lineHeight = 14.sp,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Text(
                    "Nola",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
        }
        if (isUser) {
            HistoricalPartActions(message.historicalParts.filterNot { part ->
                val history = part.projection
                history.canonicalKind == "text" && history.expertMentions != null &&
                    history.canonicalText?.let { text -> text.toByteArray(Charsets.UTF_8).size.toLong() == history.canonicalTextUTF8Bytes } == true
            })
            if (!readOnlyHistory) CompactionSourceActions(conversationId, message.canonicalParts, onCompactionSourceRequested)
            ModelAttemptDisclosures(message.canonicalParts)
        }
        if (isUser) {
            if (visibleText.isNotBlank()) {
                val userBubbleShape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp, bottomEnd = 6.dp, bottomStart = 20.dp)
                val screenWidthDp = androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp
                val bubbleMaxWidth = (screenWidthDp * 0.82f).dp.coerceAtMost(520.dp)
                val mentionAccent = NolaColors.userBubbleMention
                val userTextColor = NolaColors.userBubbleText
                val styledUserText = remember(visibleText, message.id, message.meta, mentionAccent, onExpertMention) {
                    buildAnnotatedString {
                        append(visibleText)
                        val refs = runCatching { historyMentions(message.text, message.expertMentionHistory()) }.getOrDefault(emptyList())
                        for (ref in refs) {
                            if (!visibleText.startsWith(ref.label, ref.start)) continue
                            addStyle(SpanStyle(color = mentionAccent, fontWeight = FontWeight.SemiBold), ref.start, ref.end)
                            if (onExpertMention != null) addLink(androidx.compose.ui.text.LinkAnnotation.Clickable(
                                ref.agentId, linkInteractionListener = { onExpertMention(ref) }), ref.start, ref.end)
                        }
                    }
                }
                Box(
                    modifier = Modifier.fillMaxWidth(),
                    contentAlignment = Alignment.CenterEnd,
                ) {
                    Surface(
                        modifier = Modifier.widthIn(max = bubbleMaxWidth),
                        color = NolaColors.userBubble,
                        contentColor = userTextColor,
                        border = androidx.compose.foundation.BorderStroke(0.75.dp, NolaColors.userBubbleBorder),
                        shape = userBubbleShape,
                    ) {
                        Text(
                            text = styledUserText,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 11.dp),
                            style = MaterialTheme.typography.bodyLarge.copy(
                                fontSize = 15.5.sp,
                                lineHeight = 23.sp,
                            ),
                            color = userTextColor,
                        )
                    }
                }
            }
            attachments.forEach { attachment ->
                Row(
                    modifier = Modifier
                        .widthIn(max = 420.dp)
                        .padding(top = 6.dp)
                        .clip(RoundedCornerShape(NolaRadius.md))
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.58f))
                        .clickable {
                            runCatching {
                                val intent = Intent(Intent.ACTION_VIEW).apply {
                                    setDataAndType(
                                        Uri.parse(attachment.uri),
                                        attachment.mimeType
                                    )
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                }
                                context.startActivity(Intent.createChooser(intent, attachment.name))
                            }.onFailure {
                                android.widget.Toast.makeText(
                                    context,
                                    context.getString(R.string.common_open_link_failed),
                                    android.widget.Toast.LENGTH_SHORT,
                                ).show()
                            }
                        }
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 12.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(9.dp)
                ) {
                    Icon(
                        if (attachment.mimeType.startsWith("image/")) Icons.Filled.Image else Icons.Filled.Description,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(22.dp)
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            attachment.name,
                            style = MaterialTheme.typography.labelLarge,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        Text(
                            listOf(attachment.type, attachment.sizeLabel)
                                .filter { it.isNotBlank() }
                                .joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }
        } else {
            val assistantCardShape = RoundedCornerShape(NolaRadius.message)
            val assistantCardFill = assistantContainerColor ?: MaterialTheme.colorScheme.surface
            Box(modifier = Modifier.replyAttributionAccentBar(replyAttribution)) {
            Column(
                modifier = Modifier
                    .widthIn(max = compactExpertWidth?.coerceAtMost(720.dp) ?: 720.dp)
                    .clip(assistantCardShape)
                    .background(assistantCardFill, assistantCardShape)
                    .border(0.75.dp, NolaColors.hairlineBorder, assistantCardShape)
                    .padding(horizontal = if (assistantContainerColor == null) 16.dp else expertPadding, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                if (isRetryingModel || isCompactingContext) {
                    Row(
                        modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(14.dp),
                            strokeWidth = 1.5.dp,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = stringResource(if (isCompactingContext) R.string.chat_context_compacting else R.string.chat_model_retrying),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                if (
                    !hasCanonicalActivities && (
                        (thinkingEnabled && thinking.isNotEmpty()) ||
                        (
                            isStreaming &&
                                message.text.isEmpty() &&
                                visibleHostToolEvents.isEmpty() &&
                                skillRuns.isEmpty() &&
                                taskHandles.isEmpty()
                        )
                    )
                ) {
                    ThinkingBlock(
                        thinking = if (thinkingEnabled) thinking else "",
                        finished = !isStreaming || (thinkingFinished && message.text.isNotEmpty())
                    )
                }
                if (message.canonicalParts.isNotEmpty()) {
                    val blocks = canonicalMessageBlocks(message.canonicalParts.filterNot { it is ConversationProjectionV1.Part.Source || it is ConversationProjectionV1.Part.Citation })
                    val hasStreamingText = isStreaming && blocks.any {
                        it is CanonicalMessageBlock.Part &&
                            it.part is ConversationProjectionV1.Part.Text &&
                            it.part.disclosedMarkdown.isNotBlank()
                    }
                    blocks.forEach { block ->
                        val blockIsLive = block is CanonicalMessageBlock.Activity && isActivityBlockLive(block, blocks, isStreaming)
                        if (block is CanonicalMessageBlock.Activity && block.parts.none { part ->
                            part is ConversationProjectionV1.Part.Tool || (thinkingEnabled && part is ConversationProjectionV1.Part.Reasoning &&
                                (!part.summary.isNullOrBlank() || part.partId == visibleReasoningPlaceholderId(block.parts, blockIsLive)))
                        }) return@forEach
                        key(block.key) {
                        Column(Modifier.testTag("chat.part.${block.key}")) { when (block) {
                            is CanonicalMessageBlock.Activity -> CanonicalActivityCards(
                                block.parts,
                                blockIsLive,
                                activityChoices,
                                { activityChoices = it },
                                onReadText,
                                thinkingEnabled,
                                hasStreamingText = hasStreamingText,
                            )
                            is CanonicalMessageBlock.Part -> when (val part = block.part) {
                                is ConversationProjectionV1.Part.Text -> if (part.disclosedMarkdown.isNotEmpty()) StreamingText(
                                    text = part.disclosedMarkdown, isStreaming = isStreaming, revealOnFirstComposition = revealOnFirstComposition,
                                    modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp))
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
                                is ConversationProjectionV1.Part.Error -> CanonicalErrorPart(part, onReadText)
                                is ConversationProjectionV1.Part.UiAction -> if (part.summary.isNotBlank()) Text(part.summary)
                                is ConversationProjectionV1.Part.Compaction -> if (!readOnlyHistory) CompactionSourceActions(conversationId, listOf(part), onCompactionSourceRequested)
                                is ConversationProjectionV1.Part.ModelAttempt -> ModelAttemptDisclosures(listOf(part))
                                is ConversationProjectionV1.Part.Source, is ConversationProjectionV1.Part.Citation -> Unit
                                is ConversationProjectionV1.Part.Attachment -> CanonicalSourceCards(listOf(part), onReadText)
                                is ConversationProjectionV1.Part.Skill -> AgentCoreSkillRunList(skillRuns.filter { it.runId == part.runId }, Modifier.fillMaxWidth(), live = isStreaming)
                                is ConversationProjectionV1.Part.Task -> AgentCoreTaskList(
                                    tasks = taskHandles.filter { it.id == part.taskId },
                                    loadDetail = loadTaskDetail?.let { loader -> { task, before -> loader(task, message.meta?.get("nola.canonicalMessageID") ?: message.id, before) } },
                                    recovery = taskRecovery?.let { action -> { task, decision, submit -> action(task, message.meta?.get("nola.canonicalMessageID") ?: message.id, decision, submit) } },
                                    controls = mapOf(part.taskId to part), guidance = taskGuidance, onCancel = onCancelTask,
                                    onSendGuidance = onSendTaskGuidance, modifier = Modifier.fillMaxWidth())
                                else -> Unit
                            }
                        } }
                    } }
                } else {
                    if (visibleHostToolEvents.isNotEmpty()) HostToolTimeline(visibleHostToolEvents, Modifier.fillMaxWidth())
                    if (skillRuns.isNotEmpty()) AgentCoreSkillRunList(skillRuns, Modifier.fillMaxWidth(), live = isStreaming)
                    if (taskHandles.isNotEmpty()) AgentCoreTaskList(tasks = taskHandles, controls = emptyMap(),
                        loadDetail = loadTaskDetail?.let { loader -> { task, before -> loader(task, message.id, before) } },
                        recovery = taskRecovery?.let { action -> { task, decision, submit -> action(task, message.id, decision, submit) } },
                        guidance = taskGuidance, onCancel = onCancelTask, onSendGuidance = onSendTaskGuidance, modifier = Modifier.fillMaxWidth())
                    if (message.text.isNotEmpty()) StreamingText(message.text, isStreaming = isStreaming,
                        revealOnFirstComposition = revealOnFirstComposition, modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp))
                }
                if (message.meta?.get(com.nola.domain.projection.CONVERSATION_SURFACE_MESSAGE_STATE_META_KEY) == "failed") {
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
        val copyText = if (isUser) visibleText else executionAnswer(message.canonicalParts, message.text)
        val canRegenerate = !isUser && !readOnlyHistory && onRegenerate != null && !isStreaming
        val canEditResend = isUser && !readOnlyHistory && onResendEditedMessage != null
        if (copyText.isNotBlank() || canRegenerate || canEditResend) androidx.compose.foundation.layout.FlowRow(
            modifier = Modifier.padding(top = if (isUser) 2.dp else 4.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalArrangement = Arrangement.spacedBy(0.dp)
        ) {
            if (copyText.isNotBlank()) {
                MessageCopyAction(copyText, compact = isUser)
                if (!readOnlyHistory && onQuote != null && !isStreaming) {
                    TextButton(
                        onClick = { onQuote(copyText) },
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                        modifier = Modifier.heightIn(min = 40.dp).testTag("chat.message.quote.${message.id}"),
                    ) {
                        Text(
                            stringResource(R.string.chat_quote),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            if (canRegenerate) {
                TextButton(
                    enabled = !isConversationGenerating,
                    onClick = onRegenerate,
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                    modifier = Modifier.heightIn(min = 40.dp).testTag("chat.message.regenerate.${message.id}"),
                ) {
                    Text(
                        stringResource(R.string.chat_regenerate),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (canEditResend) {
                MessageEditAction(message, generating = isConversationGenerating, onResend = onResendEditedMessage)
            }
        }
    }
    }
    }
}

@Composable
private fun CompactionSourceActions(
    conversationId: String?,
    parts: List<ConversationProjectionV1.Part>,
    onRequested: (CompactionSourceNavigator.Request) -> Unit,
) {
    parts.filterIsInstance<ConversationProjectionV1.Part.Compaction>().forEach { compaction ->
        if (conversationId == null || compaction.sourceItemIds.isEmpty()) {
            return@forEach
        }
        Card(
            onClick = {
                onRequested(
                    CompactionSourceNavigator.Request(
                        conversationId = conversationId,
                        compactionPartId = compaction.partId,
                        sourceItemIds = compaction.sourceItemIds,
                        sourceFingerprint = compaction.sourceFingerprint,
                    )
                )
            },
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 6.dp),
            colors = CardDefaults.cardColors(
                containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.32f),
            ),
        ) {
            Column(Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                Text(
                    stringResource(R.string.compaction_source_action, compaction.sourceItemIds.size),
                    style = MaterialTheme.typography.labelLarge,
                )
                if (compaction.summary.isNotBlank()) {
                    Text(
                        compaction.summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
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
                Icon(if (presentation.isFailure) Icons.Default.Error else if (presentation.kind == ModelAttemptPresentation.Kind.Cancelled)
                    Icons.Default.Stop else Icons.Default.History, contentDescription = null,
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
private fun AgentCoreSkillRunList(
    runs: List<AgentCoreSkillRun>,
    modifier: Modifier = Modifier,
    live: Boolean = false,
) {
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(7.dp)) {
        runs.forEach { run ->
            AgentCoreSkillRunCard(run = run, live = live)
        }
    }
}

@Composable
private fun AgentCoreSkillRunCard(run: AgentCoreSkillRun, live: Boolean) {
    var details by remember(run.runId) { mutableStateOf(false) }
    val incomplete = !live && !run.status.isTerminal
    val name = if (run.skillId == "conduct-deep-research" && (run.displayName.isBlank() || run.displayName == run.skillId))
        stringResource(R.string.chat_skill_deep_research) else run.displayName.ifBlank { run.skillId }
    val label = if (incomplete) R.string.chat_skill_run_incomplete else when (run.status) {
        AgentCoreSkillRunStatus.Running -> R.string.chat_skill_run_running
        AgentCoreSkillRunStatus.WaitingForCatalog -> R.string.chat_skill_run_waiting
        AgentCoreSkillRunStatus.Completed -> R.string.chat_skill_run_completed
        AgentCoreSkillRunStatus.Failed -> R.string.chat_skill_run_failed
        AgentCoreSkillRunStatus.Cancelled -> R.string.chat_skill_run_cancelled
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(name, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Text(stringResource(label), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        androidx.compose.material3.IconButton(onClick = { details = true }) {
            Icon(Icons.Filled.Info, stringResource(R.string.canonical_details), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    if (details) NolaAlertDialog(onDismissRequest = { details = false }, title = { Text(name) },
        text = { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.chat_skill_run_usage, run.usage.modelTurns, run.usage.toolCalls, run.usage.elapsedMillis / 1000))
            run.failure?.takeIf(String::isNotBlank)?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        } }, confirmButton = { TextButton(onClick = { details = false }) { Text(stringResource(R.string.common_done)) } })
}

@Composable
private fun AgentCoreTaskList(
    tasks: List<AgentCoreTaskHandle>,
    controls: Map<String, com.nola.domain.projection.ConversationProjectionV1.Part.Task>,
    loadDetail: (suspend (AgentCoreTaskHandle, Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)?,
    recovery: (suspend (AgentCoreTaskHandle, com.nola.data.local.UnknownEffectRecoveryDecision?, Boolean) -> Pair<UnknownEffectRecoveryPresentation?, Boolean>)?,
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
                    recovery = recovery?.let { action -> { decision, submit -> action(task, decision, submit) } },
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
    control: com.nola.domain.projection.ConversationProjectionV1.Part.Task?,
    loadDetail: (suspend (Long?) -> com.nola.domain.projection.ConversationProjectionWindowV1)?,
    recovery: TaskRecoveryCommand?,
    guidance: AgentCoreTaskGuidanceQueue?,
    onCancel: () -> Unit,
    onSendGuidance: suspend (String) -> Boolean,
) {
    var showDetail by remember(task.id) { mutableStateOf(false) }
    if (showDetail && loadDetail != null) key(task.ownerSessionId, task.ownerTurnId, task.id) {
        TaskChildDetailSheet(loadDetail, recovery) { showDetail = false }
    }
    val reduceMotion = rememberReduceMotionEnabled()
    var expanded by remember(task.id) { mutableStateOf(false) }
    var draft by rememberSaveable(task.ownerSessionId, task.ownerTurnId, task.id) { mutableStateOf("") }
    var sendingGuidance by remember(task.ownerSessionId, task.ownerTurnId, task.id) { mutableStateOf(false) }
    val guidanceScope = rememberCoroutineScope()
    val active = task.state.isActive
    val waitingForInput = control?.state == ConversationProjectionV1.ActivityState.WaitingForInput
    val stallTimeout = task.isStallTimeout
    val stallWarning = task.isStallWarning
    val terminalIcon = when (task.state) {
        AgentCoreTaskState.Sealed -> Icons.Filled.Info
        AgentCoreTaskState.Completed -> Icons.Filled.Check
        AgentCoreTaskState.Failed -> Icons.Filled.Error
        AgentCoreTaskState.Cancelled -> Icons.Filled.Close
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
        stallTimeout -> MaterialTheme.colorScheme.error
        stallWarning -> com.nola.ui.components.NolaColors.warning
        task.cancelRequested && active -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.primary
    }
    val readableDetailText = when {
        task.hasStallAlert -> task.statusMessage?.takeIf { it.isNotBlank() }
        else -> task.statusMessage?.takeIf { it.isNotBlank() } ?: task.currentStep?.takeIf { it.isNotBlank() }
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(NolaRadius.md))
            .background(
                when {
                    stallTimeout -> MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.28f)
                    stallWarning -> com.nola.ui.components.NolaColors.warning.copy(alpha = 0.10f)
                    else -> MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.34f)
                }
            ),
    ) {
        val toggleLabel = stringResource(if (expanded) R.string.common_collapse else R.string.common_expand)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .testTag("chat.task.card.${task.id}")
                .clickable(role = Role.Button, onClickLabel = toggleLabel) { expanded = !expanded }
                .padding(horizontal = 11.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (stallTimeout || stallWarning) {
                Icon(
                    imageVector = Icons.Filled.Warning,
                    contentDescription = statusBadgeText,
                    modifier = Modifier.size(18.dp),
                    tint = if (stallTimeout) MaterialTheme.colorScheme.error else com.nola.ui.components.NolaColors.warning,
                )
            } else if (waitingForInput) {
                Icon(Icons.Filled.Info, contentDescription = null, modifier = Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.tertiary)
            } else if (active) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp).testTag("chat.task.running.${task.id}"), strokeWidth = 2.dp)
            } else if (terminalIcon != null) {
                Icon(
                    imageVector = terminalIcon,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                    tint = when (task.state) {
                        AgentCoreTaskState.Sealed -> MaterialTheme.colorScheme.onSurfaceVariant
                        AgentCoreTaskState.Completed -> MaterialTheme.colorScheme.primary
                        else -> MaterialTheme.colorScheme.error
                    },
                )
            }
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                val fallbackTaskTitle = stringResource(
                    when (task.kind) {
                        AgentCoreTaskKind.Agent -> R.string.chat_task_agent
                        AgentCoreTaskKind.Tool -> R.string.chat_task_tool
                        AgentCoreTaskKind.Skill -> R.string.chat_task_skill
                        AgentCoreTaskKind.DataRefresh -> R.string.chat_task_data_refresh
                    },
                )
                Text(
                    text = task.lineage.title?.takeIf(String::isNotBlank) ?: fallbackTaskTitle,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                )
                if (statusBadgeText != null) {
                    Text(
                        text = statusBadgeText,
                        style = MaterialTheme.typography.labelSmall,
                        color = statusBadgeTint,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                readableDetailText?.let { step ->
                    Text(step, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                if (waitingForInput) ActivityStateBadge(ConversationProjectionV1.ActivityState.WaitingForInput)
                if (task.state == AgentCoreTaskState.Sealed) {
                    Text(stringResource(R.string.chat_task_sealed), style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            task.progress?.takeIf { active }?.let { progress ->
                Text("${(progress * 100).toInt()}%", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            com.nola.ui.components.NolaDisclosureChevron(
                expanded = expanded,
                reduceMotion = reduceMotion,
                modifier = Modifier.size(18.dp),
                contentDescription = toggleLabel,
            )
        }
        AnimatedVisibility(visible = expanded, enter = nolaDisclosureEnter(reduceMotion), exit = nolaDisclosureExit(reduceMotion)) {
            Column(
                modifier = Modifier.padding(start = 11.dp, end = 11.dp, bottom = 11.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (task.lineage.childSessionId != null && loadDetail != null) TextButton(
                    onClick = { showDetail = true }, modifier = Modifier.testTag("chat.task.detail.open.${task.id}")) { Text(stringResource(R.string.chat_task_details_open)) }
                guidance?.pending?.lastOrNull()?.let { pending ->
                    Text(stringResource(R.string.chat_task_guidance_pending), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
                    Text(pending.content, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                if (active && control?.supportsGuidance == true && !control.parentRunId.isNullOrBlank() && !task.cancelRequested) {
                    androidx.compose.material3.OutlinedTextField(
                        value = draft,
                        onValueChange = { draft = it },
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodySmall,
                        placeholder = { Text(stringResource(R.string.chat_task_guidance_placeholder)) },
                        trailingIcon = {
                            IconButton(
                                enabled = draft.isNotBlank() && !sendingGuidance,
                                onClick = {
                                    val submitted = draft
                                    sendingGuidance = true
                                    guidanceScope.launch {
                                        try {
                                            if (onSendGuidance(submitted.trim()) && draft == submitted) draft = ""
                                        } finally {
                                            sendingGuidance = false
                                        }
                                    }
                                },
                            ) {
                                Icon(Icons.AutoMirrored.Filled.Send, contentDescription = stringResource(R.string.chat_task_guidance_send))
                            }
                        },
                    )
                }
                if (active && control?.supportsCancellation == true && !control.parentRunId.isNullOrBlank() && !task.cancelRequested) {
                    androidx.compose.material3.TextButton(onClick = onCancel) {
                        Text(stringResource(R.string.chat_task_cancel))
                    }
                }
            }
        }
    }
}

@Composable
internal fun AnswerSourcesList(sources: List<AnswerSource>) {
    val context = LocalContext.current
    val references = sources.distinctBy { listOf(it.uri, it.section, it.page, it.lineStart, it.lineEnd) }
    var expanded by remember(sources.firstOrNull()?.id) { mutableStateOf(false) }
    val rowShape = RoundedCornerShape(11.dp)
    val rowFill = if (NolaColors.isDark) Color.White.copy(alpha = 0.06f) else MaterialTheme.colorScheme.surface
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            "${stringResource(R.string.chat_sources_title)} ${references.size}",
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        references.take(if (expanded) references.size else 3).forEachIndexed { index, source ->
            val hostLabel = remember(source.uri) { runCatching { Uri.parse(source.uri).host }.getOrNull()?.takeIf { it.isNotBlank() } }
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(rowShape)
                    .background(rowFill, rowShape)
                    .border(0.75.dp, NolaColors.hairlineBorder, rowShape)
                    .clickable(enabled = isExternalAnswerSource(source.uri), role = Role.Button) { openAnswerSource(context, source) }
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    "[${index + 1}]",
                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                    Text(
                        source.title,
                        style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (hostLabel != null) {
                        Text(
                            hostLabel,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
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
    }
}

private enum class MessageActionSheetStep { Actions, TeachFeedback }

internal fun visibleMessageDisplayText(message: ConversationMessage): String =
    if (message.role == ChatRole.user) {
        message.meta?.get(MESSAGE_DISPLAY_TEXT_META_KEY) ?: message.text
    } else {
        executionAnswer(message.canonicalParts, message.text)
    }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChatMessageActionSheet(
    message: ConversationMessage,
    displayText: String = visibleMessageDisplayText(message),
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onSaveLearning: ((String, Boolean) -> Unit)?
) {
    val reduceMotion = rememberReduceMotionEnabled()
    var step by rememberSaveable(message.id) { mutableStateOf(MessageActionSheetStep.Actions) }
    var focus by rememberSaveable(message.id) { mutableStateOf(ChatLearningFocus.Concise) }
    var note by rememberSaveable(message.id) { mutableStateOf("") }
    var appliesToFuture by rememberSaveable(message.id) { mutableStateOf(true) }
    var discard by remember { mutableStateOf(false) }
    var discardToActions by remember { mutableStateOf(false) }
    val dirty = step == MessageActionSheetStep.TeachFeedback &&
        (note.isNotEmpty() || !appliesToFuture || focus != ChatLearningFocus.Concise)
    val requestDismiss = {
        if (dirty) {
            discardToActions = false
            discard = true
        } else {
            onDismiss()
        }
    }
    val requestBackToActions = {
        if (dirty) {
            discardToActions = true
            discard = true
        } else {
            step = MessageActionSheetStep.Actions
        }
    }
    BackHandler(enabled = step == MessageActionSheetStep.TeachFeedback) {
        requestBackToActions()
    }
    if (discard) {
        com.nola.ui.components.DiscardChangesDialog(
            onDiscard = {
                discard = false
                if (discardToActions) {
                    note = ""
                    appliesToFuture = true
                    focus = ChatLearningFocus.Concise
                    step = MessageActionSheetStep.Actions
                } else {
                    onDismiss()
                }
            },
            onKeepEditing = { discard = false }
        )
    }
    val defaultStatement = stringResource(focus.statementRes)

    ModalBottomSheet(
        modifier = Modifier.dismissImeOnBlankTap(),
        onDismissRequest = requestDismiss,
        containerColor = NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = NolaDialogTokens.sheetShape,
        sheetState = com.nola.ui.components.rememberGuardedEditorSheetState(false, dirty) {
            discardToActions = false
            discard = true
        }
    ) {
        AnimatedContent(
            targetState = step,
            transitionSpec = {
                fadeIn(tween(if (reduceMotion) 0 else NolaMotion.controlState)) togetherWith
                    fadeOut(tween(if (reduceMotion) 0 else NolaMotion.fast))
            },
            label = "chat-message-action-sheet-step"
        ) { currentStep ->
            when (currentStep) {
                MessageActionSheetStep.Actions -> {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .verticalScroll(rememberScrollState())
                            .navigationBarsPadding()
                            .padding(horizontal = 18.dp)
                            .padding(bottom = 24.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Text(
                            stringResource(R.string.chat_message_actions_title),
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 4.dp)
                        )
                        Text(stringResource(R.string.canonical_reader_snapshot),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        SelectionContainer {
                            Text(
                                displayText,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(max = 260.dp)
                                    .verticalScroll(rememberScrollState())
                                    .clip(RoundedCornerShape(NolaRadius.md))
                                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.46f))
                                    .padding(horizontal = 13.dp, vertical = 11.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        ChatMessageActionRow(
                            icon = Icons.Filled.ContentCopy,
                            title = stringResource(R.string.chat_message_action_copy),
                            onClick = onCopy
                        )
                        if (onSaveLearning != null) {
                            ChatMessageActionRow(
                                icon = Icons.Filled.AutoAwesome,
                                title = stringResource(R.string.chat_message_action_teach),
                                tint = MaterialTheme.colorScheme.primary,
                                onClick = { step = MessageActionSheetStep.TeachFeedback }
                            )
                        }
                    }
                }
                MessageActionSheetStep.TeachFeedback -> {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .verticalScroll(rememberScrollState())
                            .imePadding()
                            .navigationBarsPadding()
                            .padding(horizontal = 20.dp)
                            .padding(bottom = 28.dp),
                        verticalArrangement = Arrangement.spacedBy(18.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            NolaIconButton(
                                label = stringResource(R.string.common_back),
                                onClick = requestBackToActions
                            ) {
                                Icon(painterResource(R.drawable.nola_back), contentDescription = stringResource(R.string.common_back))
                            }
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    stringResource(R.string.chat_learning_title),
                                    style = MaterialTheme.typography.titleLarge,
                                    fontWeight = FontWeight.SemiBold
                                )
                                Text(
                                    stringResource(R.string.chat_learning_subtitle),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }

                        Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
                            Text(
                                stringResource(R.string.chat_learning_preview),
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            Text(
                                displayText,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(NolaRadius.md))
                                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.52f))
                                    .padding(12.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 3,
                                overflow = TextOverflow.Ellipsis
                            )
                        }

                        Row(
                            modifier = Modifier.horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            ChatLearningFocus.entries.forEach { item ->
                                val itemSelected = focus == item
                                FilterChip(
                                    selected = itemSelected,
                                    onClick = { focus = item },
                                    colors = com.nola.ui.components.nolaChoiceChipColors(),
                                    border = com.nola.ui.components.nolaChoiceChipBorder(selected = itemSelected),
                                    label = { Text(stringResource(item.titleRes)) }
                                )
                            }
                        }

                        Column(verticalArrangement = Arrangement.spacedBy(7.dp)) {
                            Text(
                                stringResource(R.string.chat_learning_note),
                                style = MaterialTheme.typography.labelLarge,
                                fontWeight = FontWeight.SemiBold
                            )
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 92.dp)
                                    .clip(RoundedCornerShape(NolaRadius.md))
                                    .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.48f))
                                    .padding(12.dp)
                            ) {
                                BasicTextField(
                                    value = note,
                                    onValueChange = { note = it },
                                    modifier = Modifier.fillMaxWidth(),
                                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = MaterialTheme.colorScheme.onSurface),
                                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary)
                                )
                                if (note.isEmpty()) {
                                    Text(
                                        stringResource(R.string.chat_learning_note_placeholder),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f)
                                    )
                                }
                            }
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).toggleable(value = appliesToFuture, role = Role.Switch, onValueChange = { appliesToFuture = it }),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    stringResource(R.string.chat_learning_future),
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.SemiBold
                                )
                                Text(
                                    stringResource(R.string.chat_learning_future_detail),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                            NolaSwitch(checked = appliesToFuture, onCheckedChange = null)
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.End,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            TextButton(onClick = requestBackToActions) {
                                Text(stringResource(R.string.chat_learning_cancel))
                            }
                            TextButton(
                                onClick = {
                                    val detail = note.trim()
                                    onSaveLearning?.invoke(if (detail.isEmpty()) defaultStatement else "$defaultStatement $detail", appliesToFuture)
                                }
                            ) {
                                Text(stringResource(R.string.chat_learning_save), fontWeight = FontWeight.SemiBold)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ChatMessageActionRow(
    icon: ImageVector,
    title: String,
    tint: Color = MaterialTheme.colorScheme.onSurface,
    onClick: () -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clip(RoundedCornerShape(NolaRadius.md))
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Box(
            modifier = Modifier
                .size(44.dp)
                .clip(CircleShape)
                .background(tint.copy(alpha = 0.09f)),
            contentAlignment = Alignment.Center
        ) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(17.dp), tint = tint)
        }
        Text(
            title,
            style = MaterialTheme.typography.bodyLarge,
            fontWeight = FontWeight.Medium,
            color = tint
        )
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

private fun recordLearningFeedback(
    intelligence: PersonalIntelligenceCore,
    message: ConversationMessage,
    statement: String,
    appliesToFuture: Boolean
) {
    val eventID = UUID.randomUUID().toString()
    val semanticKey = "user-preference-${statement.lowercase().hashCode()}"
    intelligence.ingest(
        IntelligenceIngestRequest(
            events = listOf(
                IntelligenceEvent(
                    id = eventID,
                    source = "user_feedback",
                    kind = "response_correction",
                    subject = message.id.toString(),
                    summary = statement,
                    importance = 0.9,
                    confidence = 1.0,
                    tags = listOf("user_confirmed", if (appliesToFuture) "future_preference" else "answer_feedback"),
                    dedupe_key = semanticKey.takeIf { appliesToFuture }
                )
            ),
            memory_candidates = if (appliesToFuture) {
                listOf(
                    IntelligenceMemoryCandidate(
                        semantic_key = semanticKey,
                        statement = statement,
                        confidence = 1.0,
                        source_event_ids = listOf(eventID),
                        tags = listOf("user_confirmed", "response_preference")
                    )
                )
            } else {
                emptyList()
            },
            outcomes = listOf(
                IntelligenceTaskOutcome(
                    task_type = "conversation_response",
                    route = "chat",
                    model = message.meta?.get("model") ?: "unknown",
                    success = true,
                    user_corrected = true
                )
            )
        )
    )
}

@Composable
private fun AnswerContextFooter(message: ConversationMessage) {
    val reduceMotion = rememberReduceMotionEnabled()
    val basis = remember(message.meta) {
        message.meta?.get("nola.answerBasis").orEmpty()
            .split(',').map(String::trim).filter(String::isNotEmpty).distinct()
    }
    val learnedCount = message.meta?.get("nola.learnedCount")?.toIntOrNull() ?: 0
    if (basis.isEmpty() && learnedCount == 0) return

    var expanded by remember(message.id) { mutableStateOf(false) }
    var showPersonalIntelligence by remember(message.id) { mutableStateOf(false) }
    val sourceLabels = listOfNotNull(
        stringResource(R.string.chat_answer_source_file).takeIf { "file" in basis },
        stringResource(R.string.chat_answer_source_memory).takeIf { "memory" in basis },
        stringResource(R.string.chat_answer_source_knowledge).takeIf { "knowledge" in basis },
        stringResource(R.string.chat_answer_source_skills).takeIf { "skills" in basis },
        stringResource(R.string.chat_answer_source_tools).takeIf { "tools" in basis }
    )

    Column(modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp)) {
        @OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
        androidx.compose.foundation.layout.FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            if (sourceLabels.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .clip(RoundedCornerShape(NolaRadius.pill))
                        .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.045f))
                        .clickable(role = Role.Button) { expanded = !expanded }
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 9.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)
                ) {
                    Icon(Icons.Filled.Description, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(
                        sourceLabels.joinToString(" · "),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                    Icon(
                        if (expanded) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
                        null,
                        Modifier.size(13.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }
            if (learnedCount > 0) {
                Row(
                    modifier = Modifier
                        .clip(RoundedCornerShape(NolaRadius.pill))
                        .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.08f))
                        .clickable(role = Role.Button) { showPersonalIntelligence = true }
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 9.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)
                ) {
                    Icon(Icons.Filled.Check, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.primary)
                    Text(
                        stringResource(R.string.chat_answer_memory_updates, learnedCount),
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.primary
                    )
                }
            }
        }
        AnimatedVisibility(
            visible = expanded,
            enter = nolaDisclosureEnter(reduceMotion),
            exit = nolaDisclosureExit(reduceMotion),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth().padding(top = 7.dp)
                    .clip(RoundedCornerShape(NolaRadius.md))
                    .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.035f))
                    .padding(11.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Text(
                    stringResource(R.string.chat_answer_basis_detail),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                sourceLabels.forEach { label -> Text("• $label", style = MaterialTheme.typography.labelMedium) }
                message.meta?.get("nola.learnedPreview")?.takeIf(String::isNotBlank)?.let { preview ->
                    Text(
                        "“$preview”",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        }
    }
    if (showPersonalIntelligence) {
        PersonalIntelligenceDialog(onDismiss = { showPersonalIntelligence = false })
    }
}

@Composable
internal fun HostToolTimeline(
    events: List<HostAgentToolEvent>,
    modifier: Modifier = Modifier
) {
    val reduceMotion = rememberReduceMotionEnabled()
    val presentation = hostToolActivityPresentation(events)
    // Appending streamed events must not reset the user's disclosure choice.
    var expanded by rememberSaveable(events.firstOrNull()?.id) { mutableStateOf(false) }

    Column(
        modifier = modifier
            .clip(RoundedCornerShape(NolaRadius.lg))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.22f))
            .border(
                width = 0.5.dp,
                color = MaterialTheme.colorScheme.outline.copy(alpha = 0.16f),
                shape = RoundedCornerShape(NolaRadius.lg)
            )
            .padding(horizontal = 10.dp, vertical = 6.dp)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(8.dp))
                .clickable(role = Role.Button) { expanded = !expanded }
                .heightIn(min = 48.dp)
                .padding(horizontal = 2.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(
                Icons.Filled.QuestionAnswer,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.primary
            )
            Text(
                stringResource(R.string.chat_tool_activity),
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f)
            )
            Text(
                when (presentation.state) {
                    HostToolVisualKind.PermissionRequired ->
                        stringResource(R.string.chat_host_tool_status_permission_required)
                    HostToolVisualKind.Running ->
                        stringResource(R.string.chat_tool_activity_running_format, presentation.count)
                    HostToolVisualKind.Failed ->
                        stringResource(R.string.chat_tool_activity_failed_format, presentation.count)
                    HostToolVisualKind.Neutral -> stringResource(R.string.chat_steps_count, presentation.count)
                    HostToolVisualKind.Completed ->
                        stringResource(R.string.chat_tool_activity_completed_format, presentation.count)
                },
                style = MaterialTheme.typography.labelSmall,
                color = when (presentation.state) {
                    HostToolVisualKind.PermissionRequired -> MaterialTheme.colorScheme.tertiary
                    HostToolVisualKind.Running -> NolaColors.accent
                    HostToolVisualKind.Failed -> MaterialTheme.colorScheme.error
                    HostToolVisualKind.Neutral -> MaterialTheme.colorScheme.onSurfaceVariant
                    HostToolVisualKind.Completed -> NolaColors.success
                }
            )
            Icon(
                imageVector = if (expanded) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        AnimatedVisibility(
            visible = expanded,
            enter = nolaDisclosureEnter(reduceMotion),
            exit = nolaDisclosureExit(reduceMotion),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                events.forEach { tool ->
                    androidx.compose.runtime.key(tool.id) {
                        HostToolEventRow(tool)
                    }
                }
            }
        }
    }
}

@Composable
private fun HostToolEventRow(tool: HostAgentToolEvent) {
    val argsPreview = tool.argsPreview.ifBlank {
        tool.args.entries.joinToString(separator = "\n") { (key, value) -> "$key: $value" }
    }
    HostToolCard(
        toolName = tool.toolName,
        status = tool.status,
        argsPreview = argsPreview,
        resultSummary = tool.resultSummary,
        detailPreview = tool.detailPreview,
        fullOutputRef = tool.fullOutputRef,
        recovery = tool.recovery,
        nextAction = tool.nextAction,
        screenshotUrl = tool.screenshotUrl,
        finalUrl = tool.finalUrl,
        pageTitle = tool.pageTitle,
        downloadUrl = tool.downloadUrl,
        downloadFilename = tool.downloadFilename,
        screenshotWarning = tool.screenshotWarning,
        sensitive = tool.sensitive,
        error = tool.error,
        modifier = Modifier.fillMaxWidth()
    )
}

@Composable
fun StreamingText(
    text: String,
    isStreaming: Boolean,
    revealOnFirstComposition: Boolean = false,
    modifier: Modifier = Modifier
) {
    SmoothStreamingMarkdownRenderer(
        text = text,
        modifier = modifier
            .testTag(CHAT_STREAMING_MARKDOWN_TEST_TAG)
            .semantics { chatStreamingMarkdownSource = text }
            .padding(vertical = 2.dp),
        isStreaming = isStreaming,
        revealOnFirstComposition = revealOnFirstComposition,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun V2WorkspaceReviewSheet(
    review: V2WorkspaceReviewState,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = NolaDialogTokens.containerColor,
        tonalElevation = 0.dp,
        shape = NolaDialogTokens.sheetShape,
        contentWindowInsets = { WindowInsets(0) },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp)
                .testTag("chat.v2.workspace_review.sheet"),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.chat_v2_workspace_review),
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onRefresh, enabled = !review.loading) {
                    Text(stringResource(R.string.common_refresh))
                }
            }
            if (review.workspaceRoot.isNotBlank()) {
                Text(
                    text = review.workspaceRoot,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (review.loading) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
            review.error?.takeIf { it.isNotBlank() }?.let { err ->
                Text(
                    text = err,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            if (!review.loading && review.error == null && review.entries.isEmpty() && review.stagedDiff.isBlank() && review.unstagedDiff.isBlank()) {
                Text(
                    text = stringResource(R.string.chat_v2_workspace_review_empty),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (review.entries.isNotEmpty()) {
                NolaCard {
                    Text(
                        text = stringResource(R.string.chat_v2_workspace_review_files),
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.Medium,
                    )
                    review.entries.forEachIndexed { index, entry ->
                        if (index > 0) HorizontalDivider(thickness = 0.5.dp, color = MaterialTheme.colorScheme.outlineVariant)
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (entry.status.isNotBlank()) {
                                NolaBadge(text = entry.status, tint = MaterialTheme.colorScheme.primary)
                            }
                            Text(
                                text = if (entry.isDir) "${entry.path}/" else entry.path,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
            if (review.stagedDiff.isNotBlank()) {
                NolaCard {
                    Text(
                        text = stringResource(R.string.chat_v2_workspace_review_staged),
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        text = review.stagedDiff,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                    )
                }
            }
            if (review.unstagedDiff.isNotBlank()) {
                NolaCard {
                    Text(
                        text = stringResource(R.string.chat_v2_workspace_review_unstaged),
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        text = review.unstagedDiff,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                    )
                }
            }
            if (review.truncated) {
                Text(
                    text = stringResource(R.string.chat_v2_workspace_review_truncated),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(modifier = Modifier.height(8.dp))
        }
    }
}

@Composable
private fun ConversationBackGestureHandler(
    canHandleBack: Boolean,
    reduceMotion: Boolean,
    navigationState: SeekableTransitionState<Boolean>,
    onNavigateBack: () -> Unit,
) {
    // Isolate WindowInsets.ime read in a zero-UI composable so keyboard
    // animations do not trigger full-screen ChatScreen recomposition.
    val keyboardVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    PredictiveBackHandler(enabled = canHandleBack && !keyboardVisible) { events ->
        try {
            events.collect { event ->
                if (!reduceMotion) navigationState.seekTo(event.progress, true)
            }
            onNavigateBack()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            kotlinx.coroutines.withContext(kotlinx.coroutines.NonCancellable) {
                if (reduceMotion) navigationState.snapTo(false) else navigationState.animateTo(false)
            }
            throw cancelled
        }
    }
}
